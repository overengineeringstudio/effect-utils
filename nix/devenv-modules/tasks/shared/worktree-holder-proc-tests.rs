use super::{linux, objects, process, scopes};

#[test]
fn stat_parser_uses_last_parenthesis_and_actual_generation() {
    let mut fields = vec!["S", "7"];
    fields.extend(["0"; 17]);
    fields.push("123456");
    let stat = format!("42 (name with ) and spaces) {}", fields.join(" "));
    let parsed = process::parse_process(42, &stat).unwrap();
    assert_eq!(parsed.pid, 42);
    assert_eq!(parsed.parent, 7);
    assert_eq!(parsed.start, 123456);
    assert_eq!(parsed.state, b'S');
    assert!(process::parse_process(43, &stat).is_err());
    assert!(process::parse_process(42, "42 (short) S 7").is_err());
    assert!(process::parse_process(42, &stat.replace(") S ", ") SS ")).is_err());
}

#[test]
fn uid_parser_requires_exactly_one_complete_record() {
    assert_eq!(process::parse_uids("Name:\tx\nUid:\t1 2 3 4\n").unwrap(), [1, 2, 3, 4]);
    assert!(process::parse_uids("Uid: 1 2 3").is_err());
    assert!(process::parse_uids("Uid: 1 2 3 4 5").is_err());
    assert!(process::parse_uids("Uid: 1 2 3 4\nUid: 1 2 3 4").is_err());
    assert!(process::parse_uids("Uid: 1 2 3 4294967296").is_err());
    assert!(process::parse_uids("Uid: 1 2 3 nope").is_err());
    assert!(process::parse_uids("Name: no-uids").is_err());
}

#[test]
fn actual_self_generation_and_read_only_pins() {
    let pid = std::process::id();
    let before = process::process(pid).unwrap();
    let pidfd = linux::pin_process(pid).unwrap();
    let scope = objects::pin_magic(format!("/proc/{pid}")).unwrap();
    let pinned = objects::bounded_text(format!("{}/stat", scopes::scope_path(&scope)), 65536).unwrap();
    assert!(process::parse_process(pid, &pinned).unwrap().same_identity(&before));
    assert_eq!(process::uids(pid).unwrap(), process::parse_uids(
        &objects::bounded_text(format!("{}/status", scopes::scope_path(&scope)), 65536).unwrap()
    ).unwrap());
    let root = objects::pin_magic(format!("/proc/{pid}/root")).unwrap();
    assert!(root.metadata().unwrap().is_dir());
    assert!(objects::mount_id(&root).unwrap() > 0);
    assert!(!linux::pidfd_terminated(&pidfd).unwrap());
    let clock = linux::boot_time_ns().unwrap();
    assert!(linux::boot_time_ns().unwrap() >= clock);
    assert!(process::process(pid).unwrap().same_identity(&before));
}

#[test]
fn actual_descriptor_replacement_requires_whole_snapshot_recapture() {
    use std::fs::File;
    use std::os::fd::AsRawFd;
    use std::time::{Duration, Instant};
    unsafe extern "C" { fn dup2(old: i32, new: i32) -> i32; }

    let first = File::open("/dev/null").unwrap();
    let replacement = File::open("/dev/zero").unwrap();
    let path = format!("/proc/self/fd/{}", first.as_raw_fd());
    let deadline = Instant::now() + Duration::from_secs(10);
    let held = scopes::Held::pin(&path, deadline).unwrap();
    held.recheck(&path, deadline).unwrap();
    // SAFETY: both descriptors are live, distinct and owned by this test. The
    // first File retains sole closing ownership of its replaced descriptor.
    assert_eq!(unsafe { dup2(replacement.as_raw_fd(), first.as_raw_fd()) }, first.as_raw_fd());
    let error = held.recheck(&path, deadline).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::Interrupted);
    let diagnostic = error.to_string();
    assert!(diagnostic.contains(&format!("resource=fd slot=Some({})", first.as_raw_fd())));
    assert!(diagnostic.contains("old_type=Some(") && diagnostic.contains("new_type=Some("));
    assert!(diagnostic.contains("old_fs=Some(") && diagnostic.contains("new_fs=Some("));
    assert!(!diagnostic.contains("/proc/") && !diagnostic.contains("/dev/"));
    // The retained old object must not silently become the replacement. Only
    // a fresh complete snapshot may admit the new reference.
    assert_ne!(held.identity, scopes::Held::pin(&path, deadline).unwrap().identity);
    assert!(held.recheck(&path, deadline).is_err());
}

#[test]
#[ignore = "requires the isolated Linux VM with io_uring enabled"]
fn actual_nonpath_eventfd_and_registered_io_uring_veto() {
    use std::io::Write;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::raw::{c_int, c_long};
    use std::time::{Duration, Instant};

    unsafe extern "C" {
        fn eventfd(initial: u32, flags: c_int) -> c_int;
        fn syscall(number: c_long, ...) -> c_long;
    }

    // SAFETY: eventfd takes scalar arguments and transfers a fresh descriptor.
    let raw_event = unsafe { eventfd(0, 0x80000) };
    assert!(raw_event >= 0, "eventfd: {}", std::io::Error::last_os_error());
    // SAFETY: the successful syscall transferred this descriptor exactly once.
    let event = unsafe { OwnedFd::from_raw_fd(raw_event) };
    let event_pin = scopes::Held::pin(
        format!("/proc/self/fd/{}", event.as_raw_fd()), Instant::now() + Duration::from_secs(10),
    ).unwrap();
    assert_eq!(linux::filesystem_type(&event_pin.file).unwrap(), 0x09041934);
    assert_eq!(std::fs::read_link(scopes::scope_path(&event_pin.file)).unwrap(),
        std::path::Path::new("anon_inode:[eventfd]"));
    scopes::qualify_object(&event_pin).unwrap();

    struct Candidate(std::path::PathBuf);
    impl Drop for Candidate {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(self.0.join("candidate"));
            let _ = std::fs::remove_dir(&self.0);
        }
    }
    let root = std::env::temp_dir().join(format!("holder-kernel-object-{}-{}",
        std::process::id(), linux::boot_time_ns().unwrap()));
    std::fs::create_dir(&root).unwrap();
    let fixture = Candidate(root);
    let mut candidate = std::fs::OpenOptions::new().read(true).write(true).create_new(true)
        .open(fixture.0.join("candidate")).unwrap();
    candidate.write_all(b"registered candidate payload\n").unwrap();

    // The stable Linux io_uring_params UAPI is 120 zero-initialized bytes;
    // only the kernel reads/writes it, and no submission/completion rings are mapped.
    let mut parameters = [0u64; 15];
    // SAFETY: both supported architectures use syscall425; the writable buffer
    // is the full aligned UAPI size and remains live for this synchronous call.
    let raw_ring = unsafe { syscall(425, 2u32, parameters.as_mut_ptr()) };
    assert!(raw_ring >= 0, "io_uring_setup: {}", std::io::Error::last_os_error());
    // SAFETY: the successful setup transferred this fresh descriptor once.
    let ring = unsafe { OwnedFd::from_raw_fd(c_int::try_from(raw_ring).unwrap()) };
    let registered = [candidate.as_raw_fd()];
    // SAFETY: syscall427/IORING_REGISTER_FILES(2) receives this live ring,
    // one live regular candidate FD, and the matching one-element array length.
    let registration = unsafe { syscall(427, ring.as_raw_fd(), 2u32, registered.as_ptr(), 1u32) };
    assert_eq!(registration, 0, "io_uring_register: {}", std::io::Error::last_os_error());
    // Only the ring now retains the candidate's file reference; the veto must
    // not depend on finding that candidate as an ordinary process descriptor.
    drop(candidate);
    let ring_pin = scopes::Held::pin(
        format!("/proc/self/fd/{}", ring.as_raw_fd()), Instant::now() + Duration::from_secs(10),
    ).unwrap();
    assert_eq!(linux::filesystem_type(&ring_pin.file).unwrap(), 0x09041934);
    assert_eq!(std::fs::read_link(scopes::scope_path(&ring_pin.file)).unwrap(),
        std::path::Path::new("anon_inode:[io_uring]"));
    let error = scopes::qualify_object(&ring_pin).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::Other);
    assert_eq!(error.to_string(), "unsupported path-bearing kernel object");
}


#[test]
#[ignore = "requires root BPF privilege inside the isolated Linux VM"]
fn actual_loaded_btf_is_nonpath() {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::raw::{c_int, c_long};
    use std::time::{Duration, Instant};
    unsafe extern "C" { fn syscall(number: c_long, ...) -> c_long; }
    #[cfg(target_arch = "x86_64")]
    const BPF_SYSCALL: c_long = 321;
    #[cfg(target_arch = "aarch64")]
    const BPF_SYSCALL: c_long = 280;

    // Native-endian BTF v1 header, one signed 32-bit integer, then its name table.
    // All offsets are relative to the end of the 24-byte header.
    let mut btf = Vec::with_capacity(45);
    btf.extend_from_slice(&0xeb9fu16.to_ne_bytes());
    btf.extend_from_slice(&[1, 0]);
    for word in [24u32, 0, 16, 16, 5, 1, 1 << 24, 4, (1 << 24) | 32] {
        btf.extend_from_slice(&word.to_ne_bytes());
    }
    btf.extend_from_slice(b"\0int\0");
    assert_eq!(btf.len(), 45);
    // BPF_BTF_LOAD's first 28 bytes: btf pointer, null verifier-log pointer,
    // byte length, zero log length and level; trailing padding is initialized.
    #[repr(C)]
    struct Load {
        btf: u64,
        log: u64,
        size: u32,
        log_size: u32,
        log_level: u32,
        padding: u32,
    }
    let attr = Load {
        btf: btf.as_ptr() as u64, log: 0, size: btf.len() as u32,
        log_size: 0, log_level: 0, padding: 0,
    };
    // SAFETY: supported architectures' bpf syscall, BPF_BTF_LOAD(18), full
    // initialized aligned attr and live read-only BTF bytes; no program loaded.
    let raw = unsafe { syscall(BPF_SYSCALL, 18u32, &attr, std::mem::size_of::<Load>()) };
    assert!(raw >= 0, "BPF_BTF_LOAD: {}", std::io::Error::last_os_error());
    // SAFETY: successful load transfers exactly this fresh descriptor once.
    let btf_fd = unsafe { OwnedFd::from_raw_fd(c_int::try_from(raw).unwrap()) };
    let held = scopes::Held::pin(
        format!("/proc/self/fd/{}", btf_fd.as_raw_fd()),
        Instant::now() + Duration::from_secs(10),
    ).unwrap();
    assert_eq!(linux::filesystem_type(&held.file).unwrap(), 0x09041934);
    assert_eq!(std::fs::read_link(scopes::scope_path(&held.file)).unwrap(),
        std::path::Path::new("anon_inode:btf"));
    scopes::qualify_object(&held).unwrap();
}

#[test]
#[ignore = "requires root CAP_SYS_ADMIN inside the isolated Linux VM"]
fn actual_bpf_stats_lease_is_nonpath() {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::raw::{c_int, c_long};
    use std::time::{Duration, Instant};
    unsafe extern "C" { fn syscall(number: c_long, ...) -> c_long; }
    #[cfg(target_arch = "x86_64")]
    const BPF_SYSCALL: c_long = 321;
    #[cfg(target_arch = "aarch64")]
    const BPF_SYSCALL: c_long = 280;
    // BPF_ENABLE_STATS(32) reads only the initialized u32 runtime type(0).
    // A successful descriptor enables the guest-wide statistics static key
    // until close; it does not load a program or target a filesystem object.
    let runtime_type = 0u32;
    // SAFETY: supported architecture's bpf syscall receives a live aligned
    // four-byte attribute with exactly its initialized UAPI size.
    let raw = unsafe { syscall(BPF_SYSCALL, 32u32, &runtime_type, 4usize) };
    assert!(raw >= 0, "BPF_ENABLE_STATS: {}", std::io::Error::last_os_error());
    // SAFETY: successful enable transfers this fresh descriptor exactly once.
    let stats = unsafe { OwnedFd::from_raw_fd(c_int::try_from(raw).unwrap()) };
    let held = scopes::Held::pin(
        format!("/proc/self/fd/{}", stats.as_raw_fd()),
        Instant::now() + Duration::from_secs(10),
    ).unwrap();
    assert_eq!(linux::filesystem_type(&held.file).unwrap(), 0x09041934);
    assert_eq!(std::fs::read_link(scopes::scope_path(&held.file)).unwrap(),
        std::path::Path::new("anon_inode:bpf-stats"));
    scopes::qualify_object(&held).unwrap();
}

#[test]
#[ignore = "requires isolated Linux root with task-resource visibility"]
fn actual_departed_thread_churn_preserves_survivor_fd() {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::MetadataExt;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};
    unsafe extern "C" {
        fn gettid() -> std::os::raw::c_int;
        fn unshare(flags: std::os::raw::c_int) -> std::os::raw::c_int;
        fn mmap(address: *mut std::ffi::c_void, length: usize, protection: i32,
            flags: i32, fd: i32, offset: i64) -> *mut std::ffi::c_void;
        fn munmap(address: *mut std::ffi::c_void, length: usize) -> i32;
    }
    struct Root(std::path::PathBuf);
    impl Drop for Root {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(self.0.join("candidate"));
            let _ = std::fs::remove_dir(&self.0);
        }
    }
    struct Mapping(*mut std::ffi::c_void);
    impl Drop for Mapping {
        fn drop(&mut self) {
            // SAFETY: this owns the successful fixed-length mapping once.
            let _ = unsafe { munmap(self.0, 4096) };
        }
    }
    struct Worker {
        commands: Option<mpsc::Sender<u8>>,
        thread: Option<std::thread::JoinHandle<()>>,
    }
    impl Drop for Worker {
        fn drop(&mut self) {
            self.commands.take();
            if let Some(thread) = self.thread.take() { let _ = thread.join(); }
        }
    }
    let root = Root(std::env::temp_dir().join(format!("holder-task-churn-{}-{}",
        std::process::id(), linux::boot_time_ns().unwrap())));
    std::fs::create_dir(&root.0).unwrap();
    let candidate_path = root.0.join("candidate");
    let (commands, receive) = mpsc::channel();
    let (report, reports) = mpsc::channel();
    let thread = std::thread::spawn(move || {
        // SAFETY: unshare(CLONE_FILES) gives this surviving worker its own
        // descriptor table; collector-created pins cannot perturb that table.
        assert_eq!(unsafe { unshare(0x00000400) }, 0);
        let candidate = std::fs::OpenOptions::new().read(true).write(true)
            .create_new(true).open(candidate_path).unwrap();
        candidate.set_len(4096).unwrap();
        // SAFETY: live readable owned file, aligned zero offset, one page,
        // PROT_READ/MAP_PRIVATE; no payload dereference or shared write.
        let mapped = unsafe { mmap(std::ptr::null_mut(), 4096, 1, 2, candidate.as_raw_fd(), 0) };
        assert_ne!(mapped as isize, -1, "mmap: {}", std::io::Error::last_os_error());
        let _mapping = Mapping(mapped);
        let identity = candidate.metadata().unwrap();
        // SAFETY: gettid is an argument-free current-task identity query.
        let tid = u32::try_from(unsafe { gettid() }).unwrap();
        let mut candidate = Some(candidate);
        report.send((tid, candidate.as_ref().unwrap().as_raw_fd() as u32,
            (identity.dev(), identity.ino()))).unwrap();
        while let Ok(command) = receive.recv() {
            assert_eq!(command, 1);
            candidate.take();
            report.send((tid, 0, (0, 0))).unwrap();
        }
    });
    let worker = Worker { commands: Some(commands), thread: Some(thread) };
    let (survivor, descriptor, identity) = reports.recv().unwrap();
    let deadline = Instant::now() + Duration::from_secs(120);
    let pid = std::process::id();
    let wait_departures = |tids: &[u32]| {
        loop {
            let current = scopes::numbers(format!("/proc/{pid}/task"), deadline).unwrap();
            let remaining = tids.iter().filter(|tid| current.binary_search(tid).is_ok()).count();
            if remaining == 0 { break; }
            assert!(Instant::now() < deadline,
                "joined fixture tasks still listed at deadline: count={remaining}");
            std::thread::yield_now();
        }
    };
    for _ in 0..16 {
        let (stop, stopped) = mpsc::channel();
        let (ready, entered) = mpsc::channel();
        let transient = std::thread::spawn(move || {
            // SAFETY: argument-free current-task query.
            ready.send(u32::try_from(unsafe { gettid() }).unwrap()).unwrap();
            let _ = stopped.recv();
        });
        let transient = Worker { commands: Some(stop), thread: Some(transient) };
        let departed = entered.recv().unwrap();
        let scope = scopes::ProcessScope::discover(pid, deadline).unwrap();
        let departed_index = scope.tasks.iter().position(|task| task.identity.pid == departed).unwrap();
        drop(transient);
        // pthread join observes clear_child_tid, which precedes exit_notify /
        // release_task in Linux6.18.62. Require actual task-list disappearance,
        // not a userspace completion signal, before testing departed closure.
        wait_departures(&[departed]);
        // Real births and exits occur after discovery and before resource
        // closure, while the original surviving candidate FD remains live.
        let mut born = Vec::with_capacity(16);
        for _ in 0..16 {
            let (ready, entered) = mpsc::channel();
            let thread = std::thread::spawn(move || {
                // SAFETY: argument-free current-task identity query.
                ready.send(u32::try_from(unsafe { gettid() }).unwrap()).unwrap();
            });
            born.push(entered.recv().unwrap());
            thread.join().unwrap();
        }
        wait_departures(&born);
        scope.recheck(deadline).unwrap();
        assert!(scope.task_departed(departed_index, deadline).unwrap());
        assert!(scope.collect_resources(departed_index, deadline, None).unwrap().is_none());
        let index = scope.tasks.iter().position(|task| task.identity.pid == survivor).unwrap();
        let task = &scope.tasks[index];
        let nested = std::fs::read_dir(format!("{}/map_files", scopes::scope_path(&task.scope)))
            .err().expect("the nested per-task proc table must not expose map_files");
        assert_eq!(nested.kind(), std::io::ErrorKind::NotFound);
        assert!(!scopes::mapping_names(&task.mapping_scope, deadline).unwrap().is_empty(),
            "the same actual TID's top-level mapping scope must expose real mappings");
        let references = scope.collect_resources(index, deadline, None).unwrap()
            .expect("a surviving task must not become an empty departed slot");
        assert!(references.descriptors.iter().any(|(fd, held)| *fd == descriptor && held.identity == identity));
        assert!(references.mappings.iter().any(|(_, held)| held.identity == identity),
            "the actual file-backed candidate mapping must remain observed");
        scope.recheck_resources(index, &references, deadline, None).unwrap();
        let current = scopes::ProcessScope::discover(pid, deadline).unwrap();
        assert!(scope.same_selection(&current, deadline).unwrap());
    }
    let scope = scopes::ProcessScope::discover(pid, deadline).unwrap();
    let (stop, stopped) = mpsc::channel();
    let (ready, entered) = mpsc::channel();
    let newcomer = std::thread::spawn(move || {
        // SAFETY: argument-free current-task identity query.
        ready.send(u32::try_from(unsafe { gettid() }).unwrap()).unwrap();
        let _ = stopped.recv();
    });
    let newcomer = Worker { commands: Some(stop), thread: Some(newcomer) };
    let newcomer_tid = entered.recv().unwrap();
    assert!(scope.recheck(deadline).is_err(), "new live task must not be omitted");
    drop(newcomer);
    wait_departures(&[newcomer_tid]);
    let mut scope = scopes::ProcessScope::discover(pid, deadline).unwrap();
    let index = scope.tasks.iter().position(|task| task.identity.pid == survivor).unwrap();
    let references = scope.collect_resources(index, deadline, None).unwrap().unwrap();
    worker.commands.as_ref().unwrap().send(1).unwrap();
    reports.recv().unwrap();
    assert!(!scope.task_departed(index, deadline).unwrap());
    assert!(scope.recheck_resources(index, &references, deadline, None).is_err(),
        "live-task descriptor disappearance must not become non-holding");
    let leader = scope.tasks.iter().position(|task| task.identity.pid == pid).unwrap();
    assert!(!scope.task_departed(leader, deadline).unwrap());
    scope.identity.start += 1;
    assert!(scope.task_departed(index, deadline).is_err(),
        "failed leader-generation proof must remain protective");
    drop(worker);
}

#[test]
#[ignore = "requires isolated root Linux with per-task resource and namespace visibility"]
fn actual_large_group_task_resources_require_final_sibling_closure() {
    use std::os::fd::AsRawFd;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};
    const CHILD: &str = "HOLDER_GROUP_CLOSURE_PROBE";
    const TEST: &str = "tests::actual_large_group_task_resources_require_final_sibling_closure";
    if std::env::var_os(CHILD).is_none() {
        assert!(std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", TEST, "--nocapture"]).env(CHILD, "1")
            .status().unwrap().success());
        return;
    }
    unsafe extern "C" {
        fn unshare(flags: std::os::raw::c_int) -> std::os::raw::c_int;
        fn gettid() -> std::os::raw::c_int;
    }
    struct Worker {
        commands: Option<mpsc::Sender<u8>>,
        thread: Option<std::thread::JoinHandle<()>>,
    }
    impl Drop for Worker {
        fn drop(&mut self) {
            self.commands.take();
            if let Some(thread) = self.thread.take() { thread.join().unwrap(); }
        }
    }
    struct Root(std::path::PathBuf);
    impl Drop for Root {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }
    let root = Root(std::env::temp_dir().join(format!("holder-group-closure-{}-{}",
        std::process::id(), linux::boot_time_ns().unwrap())));
    std::fs::create_dir(&root.0).unwrap();
    std::fs::write(root.0.join("candidate"), b"retained candidate").unwrap();
    let (report, reports) = mpsc::channel();
    let mut workers = Vec::new();
    for number in 0..64 {
        let (commands, receive) = mpsc::channel();
        let report = report.clone();
        let candidate = root.0.join("candidate");
        let thread = std::thread::spawn(move || {
            // SAFETY: only this owned worker unshares its descriptor table, so
            // collector-created evidence FDs cannot perturb its task snapshot.
            assert_eq!(unsafe { unshare(0x00000400) }, 0);
            let held = std::fs::File::open(candidate).unwrap();
            // SAFETY: argument-free identity of the actual calling worker.
            let tid = u32::try_from(unsafe { gettid() }).unwrap();
            report.send((number, tid, held.as_raw_fd())).unwrap();
            while let Ok(command) = receive.recv() {
                assert_eq!(command, 1);
                let before = std::fs::File::open("/proc/thread-self/ns/mnt").unwrap();
                // SAFETY: changes only this worker's namespace; no mount
                // operation is performed and the collector remains unchanged.
                assert_eq!(unsafe { unshare(0x00020000) }, 0);
                let after = std::fs::File::open("/proc/thread-self/ns/mnt").unwrap();
                assert_ne!(objects::identity(&before).unwrap(), objects::identity(&after).unwrap());
                report.send((number, tid, held.as_raw_fd())).unwrap();
            }
        });
        workers.push(Worker { commands: Some(commands), thread: Some(thread) });
    }
    let mut targets = (0..64).map(|_| reports.recv_timeout(Duration::from_secs(5)).unwrap()).collect::<Vec<_>>();
    targets.sort_unstable_by_key(|(number, _, _)| *number);
    let deadline = Instant::now() + Duration::from_secs(20);
    let scope = scopes::ProcessScope::discover(std::process::id(), deadline).unwrap();
    scope.recheck(deadline).unwrap();
    let mut resources = Vec::new();
    for (_, tid, descriptor) in &targets {
        let index = scope.tasks.iter().position(|task| task.identity.pid == *tid).unwrap();
        let expected = objects::identity(&objects::pin_magic(format!("/proc/{tid}/fd/{descriptor}")).unwrap()).unwrap();
        let references = scope.collect_resources(index, deadline, None).unwrap().unwrap();
        assert!(references.descriptors.iter().any(|(fd, held)|
            fd == &u32::try_from(*descriptor).unwrap() && held.identity == expected));
        resources.push((index, references));
    }
    scope.recheck(deadline).unwrap();
    for (index, references) in &resources {
        scope.recheck_resources(*index, references, deadline, None).unwrap();
    }
    scope.recheck(deadline).unwrap();
    workers[0].commands.as_ref().unwrap().send(1).unwrap();
    assert_eq!(reports.recv_timeout(Duration::from_secs(5)).unwrap().0, 0);
    let (index, references) = resources.last().unwrap();
    scope.recheck_resources(*index, references, deadline, None).unwrap();
    assert!(scope.recheck(deadline).is_err(),
        "a sibling namespace change must veto the complete process even when this task is stable");
    let fresh = scopes::ProcessScope::discover(std::process::id(), deadline).unwrap();
    let (stop, stopped) = mpsc::channel();
    let (ready, entered) = mpsc::channel();
    let thread = std::thread::spawn(move || {
        ready.send(()).unwrap();
        let _ = stopped.recv();
    });
    let newcomer = Worker { commands: Some(stop), thread: Some(thread) };
    entered.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(fresh.recheck(deadline).is_err(), "new live tasks still veto final complete-group closure");
    drop(newcomer);
    drop(workers);
}

#[test]
#[ignore = "requires Linux with io_uring enabled and native FIFO support"]
fn actual_unregistered_inflight_read_is_not_excluded_by_zero_user_files() {
    use std::io::Write;
    use std::mem::ManuallyDrop;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::raw::{c_int, c_long};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::{Duration, Instant};
    unsafe extern "C" {
        fn syscall(number: c_long, ...) -> c_long;
        fn mmap(address: *mut std::ffi::c_void, length: usize, protection: c_int,
            flags: c_int, fd: c_int, offset: i64) -> *mut std::ffi::c_void;
        fn munmap(address: *mut std::ffi::c_void, length: usize) -> c_int;
        fn mkfifo(path: *const std::ffi::c_char, mode: u32) -> c_int;
    }
    struct Root(std::path::PathBuf);
    impl Drop for Root {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }
    struct Mapping { address: *mut u8, length: usize }
    impl Mapping {
        fn new(fd: c_int, length: usize, offset: i64) -> Self {
            // SAFETY: owned ring FD, checked UAPI length and fixed ring offset;
            // successful MAP_SHARED/PROT_READ|PROT_WRITE owns this exact mapping.
            let address = unsafe { mmap(std::ptr::null_mut(), length, 3, 1, fd, offset) };
            assert_ne!(address as isize, -1, "ring mmap: {}", std::io::Error::last_os_error());
            Self { address: address.cast(), length }
        }
        fn word(&self, offset: usize) -> &AtomicU32 {
            assert!(offset % 4 == 0 && offset + 4 <= self.length);
            // SAFETY: page-aligned ring mapping, bounded aligned UAPI u32
            // location. Kernel/userspace ring publication uses acquire/release.
            unsafe { &*self.address.add(offset).cast::<AtomicU32>() }
        }
    }
    impl Drop for Mapping {
        fn drop(&mut self) {
            // SAFETY: this guard exclusively owns this live mapping and length.
            let _ = unsafe { munmap(self.address.cast(), self.length) };
        }
    }
    struct ReadBuffer { bytes: ManuallyDrop<Box<[u8; 1]>>, completed: bool }
    impl Drop for ReadBuffer {
        fn drop(&mut self) {
            if self.completed {
                // SAFETY: the CQE acquire proved the kernel finished accessing
                // this buffer; its one Box has not previously been dropped.
                unsafe { ManuallyDrop::drop(&mut self.bytes); }
            }
            // On assertion unwinding with a pending request, keep this byte
            // allocated until process exit instead of freeing kernel-owned I/O
            // memory. Ring teardown cancels the owned request; no foreign task
            // is signalled. The successful path frees it normally.
        }
    }
    fn parameter(parameters: &[u64; 15], offset: usize) -> u32 {
        u32::from_ne_bytes(parameters[offset / 8].to_ne_bytes()[offset % 8..offset % 8 + 4]
            .try_into().unwrap())
    }
    let root = Root(std::env::temp_dir().join(format!("holder-unregistered-ring-{}-{}",
        std::process::id(), linux::boot_time_ns().unwrap())));
    std::fs::create_dir(&root.0).unwrap();
    let fifo = root.0.join("candidate-fifo");
    let name = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
    // SAFETY: fixed permissions and a live NUL-terminated owned fixture path.
    assert_eq!(unsafe { mkfifo(name.as_ptr(), 0o600) }, 0);
    let candidate = std::fs::OpenOptions::new().read(true).write(true).open(&fifo).unwrap();
    let identity = objects::identity(&candidate).unwrap();
    let mut parameters = [0u64; 15];
    // SAFETY: syscall425 is io_uring_setup on both supported architectures;
    // the full initialized aligned 120-byte parameter buffer remains writable.
    let raw_ring = unsafe { syscall(425, 8u32, parameters.as_mut_ptr()) };
    assert!(raw_ring >= 0, "io_uring_setup: {}", std::io::Error::last_os_error());
    // SAFETY: successful setup transferred this fresh descriptor exactly once.
    let ring = unsafe { OwnedFd::from_raw_fd(c_int::try_from(raw_ring).unwrap()) };
    let sq_entries = parameter(&parameters, 0) as usize;
    let cq_entries = parameter(&parameters, 4) as usize;
    let sq_head = parameter(&parameters, 40) as usize;
    let sq_tail = parameter(&parameters, 44) as usize;
    let sq_mask = parameter(&parameters, 48) as usize;
    let sq_array = parameter(&parameters, 64) as usize;
    let cq_head = parameter(&parameters, 80) as usize;
    let cq_tail = parameter(&parameters, 84) as usize;
    let cq_mask = parameter(&parameters, 88) as usize;
    let cq_entries_offset = parameter(&parameters, 100) as usize;
    let sq_length = sq_array + sq_entries * 4;
    let cq_length = cq_entries_offset + cq_entries * 16;
    let single_mapping = parameter(&parameters, 20) & 1 != 0;
    let sq = Mapping::new(ring.as_raw_fd(),
        if single_mapping { sq_length.max(cq_length) } else { sq_length }, 0);
    let separate_cq = (!single_mapping).then(|| Mapping::new(ring.as_raw_fd(), cq_length, 0x08000000));
    let cq = separate_cq.as_ref().unwrap_or(&sq);
    let sqes = Mapping::new(ring.as_raw_fd(), sq_entries * 64, 0x10000000);
    let mut buffer = ReadBuffer { bytes: ManuallyDrop::new(Box::new([0])), completed: false };
    let tail = sq.word(sq_tail).load(Ordering::Acquire);
    let index = (tail & sq.word(sq_mask).load(Ordering::Acquire)) as usize;
    let mut entry = [0u8; 64];
    entry[0] = 22; // IORING_OP_READ, ordinary FD, not IOSQE_FIXED_FILE.
    entry[4..8].copy_from_slice(&candidate.as_raw_fd().to_ne_bytes());
    entry[16..24].copy_from_slice(&(buffer.bytes.as_mut_ptr() as u64).to_ne_bytes());
    entry[24..28].copy_from_slice(&1u32.to_ne_bytes());
    entry[32..40].copy_from_slice(&0x12345678u64.to_ne_bytes());
    assert!(index < sq_entries);
    // SAFETY: the fixed 64-byte SQE fits this owned SQE slot. Release-publishing
    // the SQ tail below makes its initialized fields visible to the kernel.
    unsafe { std::ptr::copy_nonoverlapping(entry.as_ptr(), sqes.address.add(index * 64), 64); }
    sq.word(sq_array + index * 4).store(index as u32, Ordering::Relaxed);
    sq.word(sq_tail).store(tail + 1, Ordering::Release);
    // SAFETY: syscall426/enter submits exactly one initialized READ, no signal
    // mask or registered files; the owned FIFO is empty and held read/write.
    assert_eq!(unsafe { syscall(426, ring.as_raw_fd(), 1u32, 0u32, 0u32,
        std::ptr::null::<u8>(), 0usize) }, 1);
    drop(candidate);
    let head = cq.word(cq_head).load(Ordering::Acquire);
    assert_eq!(cq.word(cq_tail).load(Ordering::Acquire), head, "empty FIFO READ must remain pending");
    assert_eq!(sq.word(sq_head).load(Ordering::Acquire), sq.word(sq_tail).load(Ordering::Acquire));
    let deadline = Instant::now() + Duration::from_secs(5);
    let info = objects::bounded_text(format!("/proc/self/fdinfo/{}", ring.as_raw_fd()), 65536).unwrap();
    for field in ["UserFiles:", "SQEs:", "CQEs:"] {
        assert_eq!(info.lines().find_map(|line| line.strip_prefix(field)).map(str::trim), Some("0"));
    }
    for fd in scopes::numbers("/proc/self/fd", deadline).unwrap() {
        match std::fs::metadata(format!("/proc/self/fd/{fd}")) {
            Ok(metadata) => assert_ne!((metadata.dev(), metadata.ino()), identity,
                "no ordinary descriptor may retain the candidate"),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
            Err(error) => panic!("owned descriptor metadata: {error}"),
        }
    }
    let held = scopes::Held::pin(format!("/proc/self/fd/{}", ring.as_raw_fd()), deadline).unwrap();
    assert_eq!(scopes::qualify_object(&held).unwrap_err().to_string(),
        "unsupported path-bearing kernel object");
    // Nonblocking FIFO write-open proves a reader still exists after every
    // ordinary candidate FD was closed. Only the submitted ring READ owns it.
    let mut writer = std::fs::OpenOptions::new().write(true).custom_flags(0x800).open(&fifo).unwrap();
    writer.write_all(b"x").unwrap();
    drop(writer);
    while cq.word(cq_tail).load(Ordering::Acquire) == head {
        assert!(Instant::now() < deadline, "owned pending READ did not complete");
        std::thread::yield_now();
    }
    let offset = cq_entries_offset + (head & cq.word(cq_mask).load(Ordering::Acquire)) as usize * 16;
    assert_eq!(cq.word(offset).load(Ordering::Acquire), 0x12345678);
    assert_eq!(cq.word(offset + 4).load(Ordering::Acquire), 0);
    buffer.completed = true;
    assert_eq!(cq.word(offset + 8).load(Ordering::Acquire) as i32, 1);
    assert_eq!(buffer.bytes[0], b'x');
    cq.word(cq_head).store(head + 1, Ordering::Release);
}

/// Reexec rather than fork: no collector-created pin enters the owned target.
#[test]
#[ignore = "owned helper for isolated root missing-descriptor regressions"]
fn actual_missing_descriptor_worker() {
    use std::io::{BufRead, Write};
    use std::os::fd::{AsRawFd, FromRawFd};
    let Some(root) = std::env::var_os("HOLDER_MISSING_FD_ROOT") else { return; };
    let root = std::path::PathBuf::from(root);
    let mut slot = Some(std::fs::File::open(root.join("outside")).unwrap());
    let number = slot.as_ref().unwrap().as_raw_fd();
    let mut duplicate = None;
    let mut private_worker = None;
    let mut shared_workers = Vec::new();
    let mut pair_growth = Vec::new();
    let mut replacement = 0u32;
    println!("MISSING-FD-ACK {number}");
    std::io::stdout().flush().unwrap();
    for command in std::io::stdin().lock().lines() {
        match command.unwrap().as_str() {
            "close" => { slot.take(); }
            "open-outside" => {
                slot = Some(std::fs::File::open(root.join("outside")).unwrap());
                assert_eq!(slot.as_ref().unwrap().as_raw_fd(), number);
            }
            "open-candidate" => {
                slot = Some(std::fs::File::open(root.join("candidate")).unwrap());
                assert_eq!(slot.as_ref().unwrap().as_raw_fd(), number);
            }
            "open-pipe" => {
                unsafe extern "C" { fn pipe(fds: *mut i32) -> i32; }
                slot.take();
                let mut fds = [-1; 2];
                // SAFETY: the kernel initializes this owned pair on success.
                assert_eq!(unsafe { pipe(fds.as_mut_ptr()) }, 0);
                assert_eq!(fds[0], number);
                slot = Some(unsafe { std::fs::File::from_raw_fd(fds[0]) });
                drop(unsafe { std::fs::File::from_raw_fd(fds[1]) });
            }
            "open-socket" => {
                slot.take();
                let (socket, peer) = std::os::unix::net::UnixStream::pair().unwrap();
                let socket: std::os::fd::OwnedFd = socket.into();
                slot = Some(std::fs::File::from(socket));
                drop(peer);
                assert_eq!(slot.as_ref().unwrap().as_raw_fd(), number);
            }
            command @ ("open-eventfd" | "open-timerfd" | "open-signalfd" | "open-epoll"
                | "open-inotify" | "open-pidfd" | "open-perf" | "open-bpf") => {
                slot.take();
                unsafe extern "C" {
                    fn eventfd(value: u32, flags: i32) -> i32;
                    fn timerfd_create(clock: i32, flags: i32) -> i32;
                    fn signalfd(fd: i32, mask: *const u64, flags: i32) -> i32;
                    fn epoll_create1(flags: i32) -> i32;
                    fn inotify_init1(flags: i32) -> i32;
                    fn syscall(number: std::os::raw::c_long, ...) -> std::os::raw::c_long;
                }
                #[cfg(target_arch = "x86_64")]
                const PERF: std::os::raw::c_long = 298;
                #[cfg(target_arch = "aarch64")]
                const PERF: std::os::raw::c_long = 241;
                #[cfg(target_arch = "x86_64")]
                const BPF: std::os::raw::c_long = 321;
                #[cfg(target_arch = "aarch64")]
                const BPF: std::os::raw::c_long = 280;
                // Empty signal mask, disabled self CPU-clock perf event, or
                // one unattached array map: no foreign process/file is targeted.
                let mask = [0u64; 16];
                let mut perf = [0u64; 16];
                perf[0] = (128u64 << 32) | 1;
                perf[5] = 1;
                #[repr(C)]
                struct Map { kind: u32, key: u32, value: u32, entries: u32, flags: u32 }
                let map = Map { kind: 2, key: 4, value: 8, entries: 1, flags: 0 };
                // SAFETY: these initialized Linux UAPI buffers are live for
                // each call; every successful owned FD is transferred once.
                let fd = unsafe { match command {
                    "open-eventfd" => i64::from(eventfd(0, 0x80000)),
                    "open-timerfd" => i64::from(timerfd_create(1, 0x80000)),
                    "open-signalfd" => i64::from(signalfd(-1, mask.as_ptr(), 0x80000)),
                    "open-epoll" => i64::from(epoll_create1(0x80000)),
                    "open-inotify" => i64::from(inotify_init1(0x80000)),
                    "open-pidfd" => syscall(434, std::process::id(), 0u32),
                    "open-perf" => syscall(PERF, perf.as_ptr(), 0i32, -1i32, -1i32, 8u64),
                    "open-bpf" => syscall(BPF, 0u32, &map, std::mem::size_of::<Map>()),
                    _ => unreachable!(),
                }};
                assert_eq!(fd, i64::from(number), "{command}: {}", std::io::Error::last_os_error());
                slot = Some(unsafe { std::fs::File::from_raw_fd(number) });
            }
            "open-namespace" => {
                slot.take();
                slot = Some(std::fs::File::open("/proc/self/ns/mnt").unwrap());
                assert_eq!(slot.as_ref().unwrap().as_raw_fd(), number);
            }
            "open-fifo" => {
                slot.take();
                use std::os::unix::ffi::OsStrExt;
                unsafe extern "C" { fn mkfifo(path: *const std::ffi::c_char, mode: u32) -> i32; }
                let path = root.join("candidate-fifo");
                let name = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
                // SAFETY: a fresh name inside the exclusively owned fixture.
                assert_eq!(unsafe { mkfifo(name.as_ptr(), 0o600) }, 0);
                slot = Some(objects::pin_magic(&path).unwrap());
                assert_eq!(slot.as_ref().unwrap().as_raw_fd(), number);
            }
            "open-path-socket" => {
                let path = root.join("candidate-socket");
                let socket = std::os::unix::net::UnixListener::bind(&path).unwrap();
                slot.take();
                slot = Some(objects::pin_magic(&path).unwrap());
                drop(socket);
                assert_eq!(slot.as_ref().unwrap().as_raw_fd(), number);
            }
            "grow-pipe" => {
                unsafe extern "C" { fn pipe(fds: *mut i32) -> i32; }
                let mut fds = [-1; 2];
                // SAFETY: both descriptors are exclusively owned by this
                // bounded fixture; keep only its newly numbered read end.
                assert_eq!(unsafe { pipe(fds.as_mut_ptr()) }, 0);
                pair_growth.push(unsafe { std::fs::File::from_raw_fd(fds[0]) });
                drop(unsafe { std::fs::File::from_raw_fd(fds[1]) });
            }
            "open-memfd" => {
                unsafe extern "C" { fn memfd_create(name: *const std::ffi::c_char, flags: u32) -> i32; }
                slot.take();
                // SAFETY: a static terminated name; successful FD ownership
                // transfers exactly once into the target's replacement slot.
                let fd = unsafe { memfd_create(b"holder-pair\0".as_ptr().cast(), 1) };
                assert_eq!(fd, number, "memfd_create: {}", std::io::Error::last_os_error());
                slot = Some(unsafe { std::fs::File::from_raw_fd(fd) });
            }
            "duplicate" => { duplicate = Some(std::fs::File::open(root.join("candidate")).unwrap()); }
            "drop-duplicate" => { duplicate.take(); }
            "duplicate-slot" => { duplicate = Some(slot.as_ref().unwrap().try_clone().unwrap()); }
            "birth" => {
                let (ready, receive) = std::sync::mpsc::sync_channel(0);
                let (stop, wait) = std::sync::mpsc::channel();
                let candidate = root.join("candidate");
                let thread = std::thread::spawn(move || {
                    unsafe extern "C" { fn unshare(flags: i32) -> i32; }
                    // SAFETY: split only this owned fixture task's files_struct.
                    assert_eq!(unsafe { unshare(0x400) }, 0);
                    let held = std::fs::File::open(candidate).unwrap();
                    ready.send(()).unwrap();
                    wait.recv().unwrap();
                    drop(held);
                });
                receive.recv().unwrap();
                shared_workers.push((stop, thread));
            }
            "exit-leader" => {
                unsafe extern "C" {
                    fn signal(number: i32, handler: extern "C" fn(i32)) -> usize;
                    fn syscall(number: std::os::raw::c_long, ...) -> std::os::raw::c_long;
                }
                extern "C" fn exit_this_task(_: i32) {
                    #[cfg(target_arch = "x86_64")]
                    const EXIT: std::os::raw::c_long = 60;
                    #[cfg(target_arch = "aarch64")]
                    const EXIT: std::os::raw::c_long = 93;
                    // SAFETY: async-signal-safe raw exit kills only the owned
                    // receiving leader task, not the live sibling test worker.
                    unsafe { syscall(EXIT, 0i32); }
                }
                #[cfg(target_arch = "x86_64")]
                const TGKILL: std::os::raw::c_long = 234;
                #[cfg(target_arch = "aarch64")]
                const TGKILL: std::os::raw::c_long = 131;
                // SAFETY: this isolated owned child installs its own handler
                // and targets only its own thread-group leader.
                assert_ne!(unsafe { signal(10, exit_this_task) }, usize::MAX);
                let pid = std::process::id();
                assert_eq!(unsafe { syscall(TGKILL, pid, pid, 10i32) }, 0);
            }
            "private" => {
                let (ready, receive) = std::sync::mpsc::sync_channel(0);
                let (stop, wait) = std::sync::mpsc::channel();
                let candidate = root.join("candidate");
                let thread = std::thread::spawn(move || {
                    unsafe extern "C" { fn unshare(flags: i32) -> i32; }
                    // SAFETY: only this owned fixture thread's files_struct
                    // is split; no namespace or foreign task is modified.
                    assert_eq!(unsafe { unshare(0x400) }, 0);
                    let held = std::fs::File::open(candidate).unwrap();
                    ready.send(()).unwrap();
                    wait.recv().unwrap();
                    drop(held);
                });
                receive.recv().unwrap();
                private_worker = Some((stop, thread));
            }
            "large-shared" => {
                assert!(shared_workers.is_empty());
                for _ in 0..128 {
                    let (ready, receive) = std::sync::mpsc::sync_channel(0);
                    let (stop, wait) = std::sync::mpsc::channel();
                    let thread = std::thread::spawn(move || {
                        ready.send(()).unwrap();
                        wait.recv().unwrap();
                    });
                    receive.recv().unwrap();
                    shared_workers.push((stop, thread));
                }
            }
            "mutate-class" => {
                unsafe extern "C" { fn unshare(flags: i32) -> i32; }
                // SAFETY: split only this owned worker's descriptor context.
                assert_eq!(unsafe { unshare(0x400) }, 0);
            }
            "replace" => {
                unsafe extern "C" { fn dup2(old: i32, new: i32) -> i32; }
                let path = root.join(format!("replacement-{replacement}"));
                replacement += 1;
                let source = std::fs::OpenOptions::new().read(true).write(true).create_new(true)
                    .open(&path).unwrap();
                std::fs::remove_file(path).unwrap();
                // SAFETY: this fixture owns both live descriptors; slot's
                // File remains the unique closing owner of the replaced FD.
                assert_eq!(unsafe { dup2(source.as_raw_fd(), number) }, number);
            }
            "open-opaque" => {
                unsafe extern "C" { fn syscall(number: std::os::raw::c_long, ...) -> std::os::raw::c_long; }
                let mut parameters = [0u64; 15];
                // SAFETY: Linux syscall425 reads/writes a full aligned
                // io_uring_params; the fresh ring is owned exactly once below.
                let fd = unsafe { syscall(425, 2u32, parameters.as_mut_ptr()) };
                assert!(fd >= 0, "io_uring_setup: {}", std::io::Error::last_os_error());
                assert_eq!(fd, i64::from(number));
                // SAFETY: successful setup transferred this unused FD once.
                slot = Some(unsafe { std::fs::File::from_raw_fd(number) });
            }
            other => panic!("unknown owned fixture command: {other}"),
        }
        println!("MISSING-FD-ACK {number}");
        std::io::stdout().flush().unwrap();
    }
    for (stop, thread) in shared_workers {
        let _ = stop.send(());
        thread.join().unwrap();
    }
    if let Some((stop, thread)) = private_worker {
        let _ = stop.send(());
        thread.join().unwrap();
    }
}

#[derive(Clone, Copy)]
enum MissingFdCase {
    Closed, CurrentDuplicate, RetainedDuplicate, CandidateReuse, OpaqueReuse, Unstable,
    SharedClass, LinearSharedClass, PrivateClass, ClassMutation, StablePairFallback,
    NewTasks, DiscoveryBirth, ExitDuringDiscovery, ExitProcess, ExitLeader,
    StableLaterPass, LifetimeBudget, SealUnstable,
}

fn missing_fd_case(case: MissingFdCase) {
    use std::io::{BufRead, Write};
    use std::os::unix::fs::MetadataExt;
    use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
    use std::time::{Duration, Instant};
    use std::{cell::RefCell, rc::Rc};
    struct Root(std::path::PathBuf);
    impl Drop for Root {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(self.0.join("candidate"));
            let _ = std::fs::remove_file(self.0.join("outside"));
            let _ = std::fs::remove_dir(&self.0);
        }
    }
    struct Worker {
        child: Child, input: Option<ChildStdin>, output: std::io::BufReader<ChildStdout>,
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
    struct Hook;
    impl Drop for Hook {
        fn drop(&mut self) { scopes::descriptor_capture_hook(None); }
    }
    let root = Root(std::env::temp_dir().join(format!("holder-missing-fd-{}-{}",
        std::process::id(), linux::boot_time_ns().unwrap())));
    std::fs::create_dir(&root.0).unwrap();
    std::fs::write(root.0.join("outside"), b"outside").unwrap();
    std::fs::write(root.0.join("candidate"), b"candidate").unwrap();
    let metadata = std::fs::metadata(root.0.join("candidate")).unwrap();
    let candidate = (metadata.dev(), metadata.ino());
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", "tests::actual_missing_descriptor_worker", "--nocapture", "--test-threads=1"])
        .env("HOLDER_MISSING_FD_ROOT", &root.0).stdin(Stdio::piped()).stdout(Stdio::piped())
        .spawn().unwrap();
    let input = child.stdin.take();
    let output = std::io::BufReader::new(child.stdout.take().unwrap());
    let worker = Rc::new(RefCell::new(Worker { child, input, output }));
    let slot = worker.borrow_mut().ack();
    if matches!(case, MissingFdCase::CurrentDuplicate | MissingFdCase::RetainedDuplicate) {
        worker.borrow_mut().command("duplicate");
    }
    if matches!(case, MissingFdCase::PrivateClass) { worker.borrow_mut().command("private"); }
    if matches!(case, MissingFdCase::LinearSharedClass) { worker.borrow_mut().command("large-shared"); }
    if matches!(case, MissingFdCase::NewTasks | MissingFdCase::ExitProcess | MissingFdCase::ExitLeader) {
        worker.borrow_mut().command("duplicate");
    }
    let pid = worker.borrow().child.id();
    let deadline = Instant::now() + Duration::from_secs(30);
    if matches!(case, MissingFdCase::ExitDuringDiscovery) {
        let witness = scopes::ProcessWitness::capture(pid, deadline).unwrap().unwrap();
        let fixture = Rc::clone(&worker);
        let fired = Rc::new(std::cell::Cell::new(false));
        let hook_fired = Rc::clone(&fired);
        scopes::descriptor_capture_hook(Some(Box::new(move |stage| {
            if matches!(stage, scopes::DescriptorCaptureStage::TaskMembership(tgid) if tgid == pid)
                && !hook_fired.replace(true) {
                fixture.borrow_mut().child.kill().unwrap();
                fixture.borrow_mut().child.wait().unwrap();
            }
        })));
        let hook = Hook;
        let error = witness.discover(deadline).err().expect("reaped generation cannot finish discovery");
        drop(hook);
        assert!(fired.get(), "exit must occur after generation/proc/task pins are retained");
        assert!(scopes::process_lifecycle_error(&error));
        assert!(witness.terminated().unwrap());
        assert!(!witness.covers_current(deadline).unwrap());
        assert!(!scopes::process_lifecycle_error(&std::io::Error::from_raw_os_error(13)));
        assert!(!scopes::process_lifecycle_error(&std::io::Error::from(std::io::ErrorKind::Unsupported)));
        return;
    }
    let discovery_birth = Rc::new(std::cell::Cell::new(false));
    if matches!(case, MissingFdCase::DiscoveryBirth) {
        let fired = Rc::clone(&discovery_birth);
        let fixture = Rc::clone(&worker);
        scopes::descriptor_capture_hook(Some(Box::new(move |stage| {
            if matches!(stage, scopes::DescriptorCaptureStage::TaskMembership(tgid) if tgid == pid)
                && !fired.replace(true) {
                fixture.borrow_mut().command("birth");
            }
        })));
    }
    let discovery_hook = matches!(case, MissingFdCase::DiscoveryBirth).then(|| Hook);
    let mut process = scopes::ProcessScope::discover(pid, deadline).unwrap();
    let index = process.tasks.iter().position(|task| task.identity.pid == pid).unwrap();
    if matches!(case, MissingFdCase::DiscoveryBirth) {
        drop(discovery_hook);
        assert!(discovery_birth.get(), "birth must happen after the first task enumeration");
        let mut resources = Vec::new();
        for index in 0..process.tasks.len() {
            resources.push(process.collect_resources(index, deadline, None).unwrap());
        }
        assert!(process.descriptor_class_count() >= 2);
        assert!(resources.iter().flatten().any(|references|
            references.descriptors.iter().any(|(_, held)| held.identity == candidate)),
            "discovery must capture the genuinely new private task's candidate");
        process.recheck(deadline).unwrap();
        return;
    }
    if matches!(case, MissingFdCase::NewTasks | MissingFdCase::ExitProcess | MissingFdCase::ExitLeader) {
        let mut witness = scopes::ProcessWitness::capture(pid, deadline).unwrap().unwrap();
        let prior = process.collect_resources(index, deadline, None).unwrap().unwrap();
        assert!(prior.descriptors.iter().any(|(_, held)| held.identity == candidate));
        if matches!(case, MissingFdCase::NewTasks) {
            let original_tasks = process.tasks.len();
            let original_classes = process.descriptor_class_count();
            let mut admitted = Vec::new();
            for pass in 0..4 {
                worker.borrow_mut().command("birth");
                let error = process.recheck(deadline).unwrap_err();
                assert!(scopes::task_membership_changed(&error));
                if pass == 3 {
                    assert!(scopes::task_membership_changed(&process.reconcile_tasks(std::iter::empty(), deadline).unwrap_err()),
                        "the membership budget belongs to the retained process, not a new pass");
                    break;
                }
                let before = process.tasks.len();
                assert_eq!(process.reconcile_tasks(std::iter::empty(), deadline).unwrap(), 1);
                assert_eq!(process.tasks.len(), original_tasks + pass + 1);
                assert_eq!(process.descriptor_class_count(), original_classes + pass + 1);
                let fresh = process.collect_resources(before, deadline, None).unwrap().unwrap();
                assert!(fresh.descriptors.iter().any(|(_, held)| held.identity == candidate),
                    "new private files_struct must be captured, never inferred from TGID");
                assert!(fresh.root.is_some() && fresh.cwd.is_some() && fresh.exe.is_some());
                assert!(!fresh.mappings.is_empty(), "capture the new actual task's native mm view");
                process.recheck_resources(before, &fresh, deadline, None).unwrap();
                admitted.push(fresh);
                process.recheck(deadline).unwrap();
            }
            assert_eq!(admitted.len(), 3);
            assert!(prior.descriptors.iter().any(|(_, held)| held.identity == candidate),
                "birth reconciliation must retain earlier positive capabilities");
            // An actual live task with an intentionally stale generation must
            // remain UNKNOWN; numeric TID membership never authorizes reuse.
            let new_index = original_tasks;
            process.tasks[new_index].identity.start += 1;
            assert!(process.task_present(new_index, deadline).is_err());
            assert!(process.recheck(deadline).is_err());
            return;
        }
        if matches!(case, MissingFdCase::ExitLeader) {
            let siblings = process.tasks.iter().enumerate().filter_map(|(member, _)|
                (member != index).then_some(member)).map(|member|
                (member, process.collect_resources(member, deadline, None).unwrap().unwrap()))
                .collect::<Vec<_>>();
            assert!(!siblings.is_empty());
            worker.borrow_mut().command("exit-leader");
            while !matches!(process::process(pid).unwrap().state, b'Z' | b'X') {
                assert!(Instant::now() < deadline, "owned leader did not exit");
                std::thread::yield_now();
            }
            assert!(!witness.terminated().unwrap(), "a dead leader is not a dead thread group");
            assert!(!witness.departed_without_replacement(deadline).unwrap(),
                "leader-only death cannot discharge a live thread group");
            assert!(!process.terminated().unwrap());
            // PIDFD_THREAD permits opening a non-leader TID, but pidfd_poll
            // deliberately delays a zombie group leader until its last sibling
            // exits. Never turn stat Z into a fabricated departure witness.
            assert!(!process.task_departed(index, deadline).unwrap());
            for (sibling, live) in siblings {
                assert!(process.task_present(sibling, deadline).unwrap());
                assert!(!process.task_departed(sibling, deadline).unwrap());
                process.tasks[sibling].recheck(deadline).unwrap();
                let (fd, held) = live.descriptors.iter().find(|(_, held)| held.identity == candidate)
                    .expect("leader-only exit cannot erase a retained sibling candidate FD");
                scopes::qualify_object(held).unwrap();
                let pin = linux::pin_task(process.tasks[sibling].identity.pid).unwrap();
                let current = std::fs::File::from(
                    linux::inspect_process_fd(&pin, i32::try_from(*fd).unwrap()).unwrap());
                assert_eq!(objects::identity(&current).unwrap(), candidate,
                    "each authenticated live sibling still holds the actual candidate inode");
                live.qualify_retained(deadline).unwrap();
            }
            assert!(process.recheck(deadline).is_err(),
                "unprovable leader-only departure keeps the process UNKNOWN");
            prior.qualify_retained(deadline).unwrap();
        }
        worker.borrow_mut().child.kill().unwrap();
        worker.borrow_mut().child.wait().unwrap();
        assert!(witness.terminated().unwrap(), "kernel pidfd death must survive process reap");
        assert!(witness.departed_without_replacement(deadline).unwrap());
        assert!(witness.discover(deadline).is_err(), "an exited generation cannot become a live snapshot");
        assert!(process.terminated().unwrap());
        assert!(process.task_departed(index, deadline).unwrap());
        assert!(!witness.covers_current(deadline).unwrap());
        assert!(scopes::ProcessWitness::capture(pid, deadline).unwrap().is_none(),
            "ESRCH plus absent proc supplies conditional departure, never coverage of a later generation");
        prior.qualify_retained(deadline).unwrap();
        // Route an old retained capability at a different real live PID. Its
        // proc inode, not the numeric field, must refuse the rebinding.
        witness.pid = std::process::id();
        assert!(!witness.covers_current(deadline).unwrap());
        assert!(witness.terminated().unwrap());
        assert!(!witness.departed_without_replacement(deadline).unwrap(),
            "a dead witness rebound to a different live generation must not discharge it");
        return;
    }
    let races = Rc::new(std::cell::Cell::new(0));
    let captures = Rc::new(std::cell::Cell::new(0));
    let hook_captures = Rc::clone(&captures);
    let task_ids = process.tasks.iter().map(|task| task.identity.pid).collect::<std::collections::BTreeSet<_>>();
    let work = Rc::new(RefCell::new([0usize; 3]));
    let hook_work = Rc::clone(&work);
    let authenticated = Rc::new(RefCell::new(std::collections::BTreeSet::new()));
    let hook_authenticated = Rc::clone(&authenticated);
    let hook_worker = Rc::clone(&worker);
    let hook_races = Rc::clone(&races);
    let armed = Rc::new(std::cell::Cell::new(true));
    let hook_armed = Rc::clone(&armed);
    scopes::descriptor_capture_hook(Some(Box::new(move |stage| {
        match stage {
            scopes::DescriptorCaptureStage::BeforeSeal(tid) if task_ids.contains(&tid) => {
                hook_work.borrow_mut()[1] += 1;
                if tid == pid && (matches!(case, MissingFdCase::SealUnstable)
                    || matches!(case, MissingFdCase::StablePairFallback) && hook_races.get() < 6) {
                    hook_worker.borrow_mut().command("replace");
                    hook_races.set(hook_races.get() + 1);
                }
            }
            scopes::DescriptorCaptureStage::FilesComparison(left, right) => {
                assert!(task_ids.contains(&left) && task_ids.contains(&right));
                hook_work.borrow_mut()[0] += 1;
            }
            scopes::DescriptorCaptureStage::TaskMembership(tgid) if tgid == pid => {
                hook_work.borrow_mut()[2] += 1;
            }
            scopes::DescriptorCaptureStage::TaskValidated(tid) if task_ids.contains(&tid) => {
                hook_authenticated.borrow_mut().insert(tid);
            }
            scopes::DescriptorCaptureStage::BeforePin(tid, fd)
                if tid == pid && fd == slot
                    && !matches!(case, MissingFdCase::SharedClass | MissingFdCase::LinearSharedClass
                        | MissingFdCase::PrivateClass | MissingFdCase::ClassMutation
                        | MissingFdCase::StablePairFallback | MissingFdCase::SealUnstable)
                    && (hook_races.get() == 0 || matches!(case, MissingFdCase::Unstable)
                        || matches!(case, MissingFdCase::StableLaterPass) && hook_races.get() < 2
                        || matches!(case, MissingFdCase::LifetimeBudget) && hook_armed.get()) => {
                hook_worker.borrow_mut().command("close");
                hook_armed.set(false);
                hook_races.set(hook_races.get() + 1);
            }
            scopes::DescriptorCaptureStage::Missing(tid, fd) if tid == pid && fd == slot => {
                match case {
                    MissingFdCase::CandidateReuse => hook_worker.borrow_mut().command("open-candidate"),
                    MissingFdCase::OpaqueReuse => hook_worker.borrow_mut().command("open-opaque"),
                    _ => (),
                }
            }
            scopes::DescriptorCaptureStage::Complete(tid) if tid == pid => {
                hook_captures.set(hook_captures.get() + 1);
                match case {
                    MissingFdCase::Unstable => hook_worker.borrow_mut().command("open-outside"),
                    MissingFdCase::StableLaterPass if hook_captures.get() <= 2 =>
                        hook_worker.borrow_mut().command("open-outside"),
                    MissingFdCase::RetainedDuplicate => hook_worker.borrow_mut().command("drop-duplicate"),
                    _ => (),
                }
            }
            scopes::DescriptorCaptureStage::Complete(tid) if task_ids.contains(&tid) => {
                hook_captures.set(hook_captures.get() + 1);
            }
            _ => (),
        }
    })));
    let hook = Hook;
    let covered = RefCell::new(std::collections::BTreeSet::new());
    let historical_veto = std::cell::Cell::new(None);
    // Real native inode membership for this one-file test candidate. Production
    // additionally proves path/backing provenance in each supplied task scope.
    let mut negative = |task: &scopes::TaskScope, held: &scopes::Held,
        _: scopes::ResourceKind, _: bool| {
        covered.borrow_mut().insert(task.identity.pid);
        scopes::qualify_object(held)?;
        if held.identity == candidate || historical_veto.get() == Some(held.identity) {
            return Err(std::io::Error::other("candidate pin veto"));
        }
        Ok(())
    };
    if matches!(case, MissingFdCase::LifetimeBudget) {
        let mut retained = Vec::new();
        for used in 1..=3 {
            if used != 1 { worker.borrow_mut().command("open-outside"); }
            armed.set(true);
            let references = process.collect_resources(index, deadline, Some(&mut negative)).unwrap().unwrap();
            retained.push(references);
            assert_eq!(process.closing_pass_counts(), [used, used, 0, 0, 0],
                "each successful closing pass retains pins and consumes lifetime capacity");
            for references in &retained {
                references.qualify_retained(deadline).unwrap();
                process.recheck_resources(index, references, deadline, Some(&mut negative)).unwrap();
            }
            assert_eq!(process.closing_pass_counts(), [used, used, 0, 0, 0],
                "stable later phases must not require another closing capture");
        }
        let pins = retained.iter().map(scopes::References::descriptor_pin_count).sum::<usize>();
        let captures_before = captures.get();
        worker.borrow_mut().command("open-outside");
        armed.set(true);
        let error = process.collect_resources(index, deadline, Some(&mut negative)).err()
            .expect("a fourth uncertainty cannot refund retained lifetime work");
        assert!(matches!(scopes::descriptor_instability(&error),
            Some(scopes::DescriptorInstability::ProcessClosing)));
        assert!(error.to_string().contains("used-at-entry=3, attempted=0, succeeded=3"));
        assert_eq!(captures.get(), captures_before + 1, "no fourth full-process capture");
        assert_eq!(process.closing_pass_counts(), [3, 3, 0, 0, 0]);
        assert_eq!(retained.iter().map(scopes::References::descriptor_pin_count).sum::<usize>(), pins);
        for references in &retained {
            references.qualify_retained(deadline).unwrap();
            process.recheck_resources(index, references, deadline, Some(&mut negative)).unwrap();
        }
        historical_veto.set(Some(retained[0].root.as_ref().unwrap().identity));
        let error = process.recheck_resources(index, &retained[0], deadline, Some(&mut negative))
            .expect_err("a retained closing witness positive still vetoes after capacity exhaustion");
        assert_eq!(error.to_string(), "candidate pin veto");
        drop(hook);
        return;
    }
    if matches!(case, MissingFdCase::SharedClass | MissingFdCase::LinearSharedClass
        | MissingFdCase::PrivateClass | MissingFdCase::ClassMutation) {
        let phase = process.resource_phase(deadline).unwrap();
        let mut resources = Vec::new();
        for index in 0..process.tasks.len() {
            if let Some(references) = process.collect_resources(index, deadline, Some(&mut negative)).unwrap() {
                resources.push((index, references));
            }
        }
        match case {
            MissingFdCase::SharedClass | MissingFdCase::LinearSharedClass => {
                assert_eq!(process.descriptor_class_count(), 1, "requires actual KCMP_FILES authority");
                assert_eq!(captures.get(), 1, "one physical capture, not one per TID");
                assert_eq!(resources.len(), process.tasks.len());
                let first = &resources[0].1.descriptors;
                assert!(resources.iter().all(|(_, references)| Rc::ptr_eq(first, &references.descriptors)));
                let charged = resources.iter().map(|(_, references)|
                    references.uncharged_descriptor_pin_count()).sum::<usize>();
                assert_eq!(charged, first.len(), "physical budgets must not multiply by logical TIDs");
                for (index, references) in &resources {
                    assert!(references.root.is_some() && references.cwd.is_some() && references.exe.is_some());
                    for (_, held) in references.descriptors.iter() {
                        negative(&process.tasks[*index], held, scopes::ResourceKind::Fd, false).unwrap();
                    }
                }
                assert_eq!(covered.borrow().len(), process.tasks.len());
                if matches!(case, MissingFdCase::LinearSharedClass) {
                    assert!(process.tasks.len() >= 128, "owned ready thread group, not a timing fixture");
                    for (index, references) in &resources {
                        assert!(process.task_present(*index, deadline).unwrap());
                        process.recheck_resources(*index, references, deadline, Some(&mut negative)).unwrap();
                        assert!(process.task_present(*index, deadline).unwrap());
                        process.recheck_resources(*index, references, deadline, Some(&mut negative)).unwrap();
                    }
                }
            }
            MissingFdCase::PrivateClass => {
                assert!(process.descriptor_class_count() >= 2);
                assert!(resources.iter().any(|(_, references)|
                    references.descriptors.iter().any(|(_, held)| held.identity == candidate)),
                    "the private files_struct's candidate must remain observed");
                assert_eq!(captures.get(), process.descriptor_class_count());
            }
            MissingFdCase::ClassMutation => {
                assert_eq!(process.descriptor_class_count(), 1);
                worker.borrow_mut().command("mutate-class");
                assert!(process.recheck(deadline).is_err(), "equal FD contents do not preserve class authority");
                drop(phase); drop(hook); return;
            }
            _ => unreachable!(),
        }
        let refs = resources.iter().map(|(index, references)| (*index, references));
        process.finish_resource_phase(refs, deadline, Some(&mut negative)).unwrap();
        if matches!(case, MissingFdCase::LinearSharedClass) {
            let counted = *work.borrow();
            assert_eq!(counted[0], 2 * (process.tasks.len() - 1),
                "one native class admission and one final membership seal per nonrepresentative");
            assert_eq!(counted[1], 3, "physical FD pair work must not scale with logical TIDs");
            assert_eq!(counted[2], 8, "retain all four complete group boundaries, not one enumeration per live TID");
            assert_eq!(authenticated.borrow().len(), process.tasks.len(),
                "all actual task generations, credentials and native namespaces remain authenticated");
        }
        drop(phase); drop(hook); return;
    }
    let result = process.collect_resources(index, deadline, Some(&mut negative));
    drop(hook);
    assert!(races.get() > 0, "must exercise a real before-pin or before-seal FD race");
    match case {
        MissingFdCase::Closed | MissingFdCase::StableLaterPass => {
            let references = result.unwrap().unwrap();
            assert!(!references.descriptors.iter().any(|(fd, _)| *fd == slot));
            assert!(process.tasks.iter().all(|task| covered.borrow().contains(&task.identity.pid)),
                "closing proof must cover every task, not a selected representative");
            process.recheck_resources(index, &references, deadline, Some(&mut negative)).unwrap();
            process.recheck(deadline).unwrap();
            if matches!(case, MissingFdCase::StableLaterPass) {
                assert_eq!(races.get(), 2, "initial and first closing capture really lose the FD");
                assert_eq!(process.closing_pass_counts(), [2, 1, 1, 0, 0],
                    "one incomplete pass followed by an actual stable closing pass");
                assert_eq!(captures.get(), 3, "stable follow-up reuses retained physical pins");
                references.qualify_retained(deadline).unwrap();
            }
        }
        MissingFdCase::CurrentDuplicate | MissingFdCase::RetainedDuplicate | MissingFdCase::CandidateReuse => {
            let error = result.err().expect("candidate must HOLD");
            assert_eq!(error.to_string(), "candidate pin veto");
        }
        MissingFdCase::OpaqueReuse => {
            let error = result.err().expect("opaque reuse must HOLD");
            assert_eq!(error.to_string(), "unsupported path-bearing kernel object");
        }
        MissingFdCase::Unstable => {
            let error = result.err().expect("persistent uncertainty must HOLD");
            assert!(matches!(scopes::descriptor_instability(&error),
                Some(scopes::DescriptorInstability::ProcessClosing)));
            assert!(error.to_string().starts_with("process closing pass budget exhausted ("));
            assert!(error.to_string().contains("used-at-entry=0, attempted=3, succeeded=0, missing-capture=3, task-seal=0, class-seal=0"));
            assert_eq!(process.closing_pass_counts(), [3, 0, 3, 0, 0]);
            assert_eq!(races.get(), 4, "initial capture plus three full-process follow-up passes");
        }
        MissingFdCase::SealUnstable => {
            let error = result.err().expect("native slot replacement during every seal must HOLD");
            assert!(matches!(scopes::descriptor_instability(&error),
                Some(scopes::DescriptorInstability::ProcessClosing)));
            assert_eq!(process.closing_pass_counts(), [3, 0, 0, 3, 3],
                "distinguish task stable-pair exhaustion and final class-seal failures from missing pins");
            assert!(error.to_string().contains("used-at-entry=0, attempted=3, succeeded=0, missing-capture=0, task-seal=3, class-seal=3"));
            assert!(error.to_string().contains("last-failure="));
            assert!(races.get() > 3, "each pass must exhaust real native slot-seal repairs");
        }
        MissingFdCase::StablePairFallback => {
            let references = result.unwrap().unwrap();
            assert_eq!(races.get(), 6, "exhaust the original five-pass pair repair before fallback");
            assert!(process.tasks.iter().all(|task| covered.borrow().contains(&task.identity.pid)));
            process.recheck_resources(index, &references, deadline, Some(&mut negative)).unwrap();
        }
        MissingFdCase::SharedClass | MissingFdCase::LinearSharedClass | MissingFdCase::PrivateClass
            | MissingFdCase::ClassMutation | MissingFdCase::NewTasks | MissingFdCase::DiscoveryBirth
            | MissingFdCase::ExitDuringDiscovery | MissingFdCase::ExitProcess | MissingFdCase::ExitLeader
            | MissingFdCase::LifetimeBudget => unreachable!(),
    }
}

#[test]
#[ignore = "requires isolated Linux root with task-resource visibility"]
fn actual_vanished_before_pin_full_process_negative_closes() {
    missing_fd_case(MissingFdCase::Closed);
}

#[test]
#[ignore = "requires isolated Linux root with task-resource visibility"]
fn actual_vanished_slot_preserves_current_and_prior_candidate_pins() {
    missing_fd_case(MissingFdCase::CurrentDuplicate);
    missing_fd_case(MissingFdCase::RetainedDuplicate);
}

#[test]
#[ignore = "requires isolated Linux root with io_uring and task-resource visibility"]
fn actual_vanished_slot_reuse_to_candidate_or_opaque_holds() {
    missing_fd_case(MissingFdCase::CandidateReuse);
    missing_fd_case(MissingFdCase::OpaqueReuse);
}

#[test]
#[ignore = "requires isolated Linux root with task-resource visibility"]
fn actual_vanished_before_pin_process_instability_is_bounded() {
    missing_fd_case(MissingFdCase::Unstable);
}

#[test]
#[ignore = "requires isolated Linux root with task-resource visibility"]
fn actual_incomplete_closing_pass_then_stable_followup_retains_budget() {
    missing_fd_case(MissingFdCase::StableLaterPass);
}

#[test]
#[ignore = "requires isolated Linux root with task-resource visibility"]
fn actual_successful_closing_passes_remain_lifetime_bounded_across_phases() {
    missing_fd_case(MissingFdCase::LifetimeBudget);
}

#[test]
#[ignore = "requires isolated Linux root with task-resource visibility"]
fn actual_closing_slot_seal_churn_is_bounded_and_diagnosed() {
    missing_fd_case(MissingFdCase::SealUnstable);
}

#[test]
#[ignore = "requires isolated root Linux KCMP_FILES and task-resource visibility"]
fn actual_shared_files_class_captures_once_and_qualifies_every_task() {
    missing_fd_case(MissingFdCase::SharedClass);
}

#[test]
#[ignore = "requires isolated root Linux KCMP_FILES and unshare(CLONE_FILES)"]
fn actual_private_files_class_keeps_candidate_and_membership_mutation_holds() {
    missing_fd_case(MissingFdCase::PrivateClass);
    missing_fd_case(MissingFdCase::ClassMutation);
}

#[test]
#[ignore = "requires isolated root Linux KCMP_FILES and task-resource visibility"]
fn actual_process_stable_pair_exhaustion_uses_closing_witness() {
    missing_fd_case(MissingFdCase::StablePairFallback);
}

#[test]
#[ignore = "requires isolated root Linux KCMP_FILES and owned large task-resource visibility"]
fn actual_large_shared_group_phase_proof_work_is_linear() {
    missing_fd_case(MissingFdCase::LinearSharedClass);
}

#[test]
#[ignore = "requires isolated Linux root with native task-resource visibility"]
fn actual_new_task_reconciliation_captures_private_candidate_and_is_bounded() {
    missing_fd_case(MissingFdCase::NewTasks);
}

#[test]
#[ignore = "requires isolated Linux root with pidfs and native task-resource visibility"]
fn actual_process_exit_witness_survives_reap_and_rejects_pid_rebinding() {
    missing_fd_case(MissingFdCase::ExitProcess);
}

#[test]
#[ignore = "requires isolated Linux root; exits only the owned helper thread-group leader"]
fn actual_exited_leader_does_not_discharge_live_sibling_resources() {
    missing_fd_case(MissingFdCase::ExitLeader);
}

#[test]
#[ignore = "requires isolated Linux root with native task-resource visibility"]
fn actual_task_born_during_discovery_is_captured_with_its_private_candidate() {
    missing_fd_case(MissingFdCase::DiscoveryBirth);
}

#[test]
#[ignore = "requires isolated Linux root with pidfs and native task-resource visibility"]
fn actual_exit_during_discovery_has_generation_bound_native_witness() {
    missing_fd_case(MissingFdCase::ExitDuringDiscovery);
}

/// A real address-range replacement, not a synthetic directory/name fixture.
#[test]
#[ignore = "owned helper for isolated root mapping regressions"]
fn actual_mapping_reuse_worker() {
    use std::io::{BufRead, Write};
    use std::os::fd::AsRawFd;
    let Some(root) = std::env::var_os("HOLDER_MAPPING_ROOT") else { return; };
    let root = std::path::PathBuf::from(root);
    unsafe extern "C" {
        fn mmap(address: *mut std::ffi::c_void, length: usize, protection: i32,
            flags: i32, fd: i32, offset: i64) -> *mut std::ffi::c_void;
        fn munmap(address: *mut std::ffi::c_void, length: usize) -> i32;
    }
    struct Mapping(*mut std::ffi::c_void);
    impl Drop for Mapping {
        fn drop(&mut self) {
            // SAFETY: the owned helper exclusively owns this page.
            assert_eq!(unsafe { munmap(self.0, 4096) }, 0);
        }
    }
    let initial = std::env::var("HOLDER_MAPPING_INITIAL").unwrap();
    let file = std::fs::File::open(root.join(initial)).unwrap();
    // SAFETY: file-backed private read-only mapping; no dereference.
    let address = unsafe { mmap(std::ptr::null_mut(), 4096, 1, 2, file.as_raw_fd(), 0) };
    assert_ne!(address as isize, -1);
    let mapping = Mapping(address);
    drop(file);
    println!("MAPPING-ACK");
    std::io::stdout().flush().unwrap();
    for command in std::io::stdin().lock().lines() {
        let file = std::fs::File::open(root.join(command.unwrap())).unwrap();
        // SAFETY: MAP_FIXED replaces ONLY this helper's exclusively owned
        // mapping, at the identical range. The RAII guard keeps ownership.
        let replacement = unsafe { mmap(mapping.0, 4096, 1, 2 | 0x10, file.as_raw_fd(), 0) };
        assert_eq!(replacement, mapping.0);
        drop(file);
        println!("MAPPING-ACK");
        std::io::stdout().flush().unwrap();
    }
}

fn mapping_reuse_case(initial: &'static str, replacement: &'static str,
    expect_hold: bool, exhaust_closing: bool) {
    use std::io::{BufRead, Write};
    use std::os::unix::fs::MetadataExt;
    use std::{cell::{Cell, RefCell}, rc::Rc};
    use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
    use std::time::{Duration, Instant};
    struct Root(std::path::PathBuf);
    impl Drop for Root {
        fn drop(&mut self) {
            for name in ["outside", "replacement", "candidate"] {
                let _ = std::fs::remove_file(self.0.join(name));
            }
            let _ = std::fs::remove_dir(&self.0);
        }
    }
    struct Worker { child: Child, input: Option<ChildStdin>, output: std::io::BufReader<ChildStdout> }
    impl Worker {
        fn ack(&mut self) {
            loop {
                let mut line = String::new();
                assert_ne!(self.output.read_line(&mut line).unwrap(), 0);
                if line.trim_end().ends_with("MAPPING-ACK") { break; }
            }
        }
        fn replace(&mut self, name: &str) {
            writeln!(self.input.as_mut().unwrap(), "{name}").unwrap();
            self.input.as_mut().unwrap().flush().unwrap();
            self.ack();
        }
    }
    impl Drop for Worker {
        fn drop(&mut self) { self.input.take(); let _ = self.child.wait(); }
    }
    struct Hook;
    impl Drop for Hook {
        fn drop(&mut self) { scopes::descriptor_capture_hook(None); }
    }
    let root = Root(std::env::temp_dir().join(format!("holder-mapping-{}-{}",
        std::process::id(), linux::boot_time_ns().unwrap())));
    std::fs::create_dir(&root.0).unwrap();
    for name in ["outside", "replacement", "candidate"] {
        std::fs::write(root.0.join(name), [0u8; 4096]).unwrap();
    }
    let identity = |name| {
        let metadata = std::fs::metadata(root.0.join(name)).unwrap();
        (metadata.dev(), metadata.ino())
    };
    let old = identity(initial);
    let candidate = identity("candidate");
    let replacement_identity = identity(replacement);
    assert_ne!(old, replacement_identity);
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", "tests::actual_mapping_reuse_worker", "--nocapture", "--test-threads=1"])
        .env("HOLDER_MAPPING_ROOT", &root.0).env("HOLDER_MAPPING_INITIAL", initial)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let input = child.stdin.take();
    let output = std::io::BufReader::new(child.stdout.take().unwrap());
    let worker = Rc::new(RefCell::new(Worker { child, input, output }));
    worker.borrow_mut().ack();
    let pid = worker.borrow().child.id();
    let deadline = Instant::now() + Duration::from_secs(30);
    let witness = scopes::ProcessWitness::capture(pid, deadline).unwrap().unwrap();
    let charged = Rc::new(Cell::new(0usize));
    let mut process = scopes::ProcessScope::discover(pid, deadline).unwrap();
    process.use_memory_classes(scopes::MemoryClasses::with_budget(Rc::clone(&charged), 1048576)).unwrap();
    let index = process.tasks.iter().position(|task| task.identity.pid == pid).unwrap();
    let fired = Rc::new(Cell::new(false));
    let hook_fired = Rc::clone(&fired);
    let hook_worker = Rc::clone(&worker);
    scopes::descriptor_capture_hook(Some(Box::new(move |stage| {
        if matches!(stage, scopes::DescriptorCaptureStage::MapPinned(tid, identity)
            if tid == pid && (identity == old || (exhaust_closing && identity == replacement_identity)))
            && (exhaust_closing || !hook_fired.get()) {
            hook_fired.set(true);
            let target = if exhaust_closing && matches!(stage,
                scopes::DescriptorCaptureStage::MapPinned(_, identity) if identity == replacement_identity)
            { initial } else { replacement };
            hook_worker.borrow_mut().replace(target);
        }
    })));
    let _hook = Hook;
    let seen = RefCell::new(std::collections::BTreeSet::new());
    let mut negative = |_: &scopes::TaskScope, held: &scopes::Held,
        kind: scopes::ResourceKind, fresh: bool| {
        scopes::qualify_object(held)?;
        if matches!(kind, scopes::ResourceKind::Map) {
            seen.borrow_mut().insert(held.identity);
            assert!(!fresh, "mapping pins are reserved before repair proof callbacks");
            if held.identity == candidate { return Err(std::io::Error::other("candidate map veto")); }
        }
        Ok(())
    };
    let captured = process.collect_resources(index, deadline, Some(&mut negative));
    assert!(fired.get(), "actual old object must be pinned before native range replacement");
    if !expect_hold || initial == "candidate" {
        assert!(seen.borrow().contains(&old), "old pinned mapping must be proved before recapture");
    }
    if exhaust_closing {
        let error = captured.err().expect("persistent real map replacement must exhaust closing");
        assert!(error.to_string().contains("process mapping closing passes exhausted"));
        assert!(scopes::process_lifecycle_error(&error),
            "typed native churn may enroll a retained whole-group departure witness");
        assert!(!witness.terminated().unwrap(),
            "mapping churn alone must not claim that the live owner departed");
        assert!(seen.borrow().contains(&old) && seen.borrow().contains(&replacement_identity),
            "every retained old/replacement object must undergo native negative proof");
        worker.borrow_mut().child.kill().unwrap();
        worker.borrow_mut().child.wait().unwrap();
        assert!(witness.departed_without_replacement(deadline).unwrap(),
            "only actual retained-pidfd exit can discharge this generation");
        return;
    }
    if expect_hold {
        assert!(captured.is_err(), "old or newly captured holder-positive must never become negative");
        assert!(seen.borrow().contains(&candidate), "the native mapped candidate must cause the veto");
        assert!(!scopes::process_lifecycle_error(captured.as_ref().err().unwrap()),
            "a candidate-positive repair failure never becomes lifecycle evidence");
    } else {
        let references = captured.unwrap().unwrap();
        assert!(references.mappings.iter().any(|(_, held)| held.identity == old),
            "old pin survives even though its range now points to another native object");
        assert!(seen.borrow().contains(&replacement_identity));
        assert!(charged.get() > 0, "new retained pins use cumulative native budget");
        assert!(charged.get() >= references.mappings.len(),
            "initial and repair map snapshots reserve cumulative physical pins");
        let before = charged.get();
        process.recheck_resources(index, &references, deadline, Some(&mut negative)).unwrap();
        assert_eq!(charged.get(), before, "a sealed witness must not be charged again");
        references.qualify_retained(deadline).unwrap();
    }
}

#[test]
#[ignore = "requires isolated Linux root with native map_files visibility"]
fn actual_same_mapping_range_reuse_closes_and_retains_both_objects() {
    mapping_reuse_case("outside", "replacement", false, false);
    mapping_reuse_case("outside", "replacement", false, true);
}

#[test]
#[ignore = "requires isolated Linux root with native map_files visibility"]
fn actual_replaced_mapping_keeps_old_holder_positive() {
    mapping_reuse_case("candidate", "replacement", true, false);
}

#[test]
#[ignore = "requires isolated Linux root with native map_files visibility"]
fn actual_mapping_range_reuse_cannot_hide_new_holder_positive() {
    mapping_reuse_case("outside", "candidate", true, false);
}

/// Privileged lane: isolated host-root Linux, KCMP_VM/KCMP_FILES, pidfs,
/// pidfd_getfd and map_files visibility. Run serially in a 60-second scope with
/// PrivateMounts=yes, MemoryMax=512M, TasksMax=2048, LimitNOFILE=524288.
/// No io_uring capability is claimed: its existing tests remain independent.
struct MemoryFixture {
    child: std::process::Child,
    input: Option<std::process::ChildStdin>,
    output: std::io::BufReader<std::process::ChildStdout>,
    root: std::path::PathBuf,
    parent: u32,
    member: u32,
    members: Vec<u32>,
    negative_slot: Option<u32>,
    generations: Vec<process::Process>,
    pidfds: Vec<std::os::fd::OwnedFd>,
}

impl MemoryFixture {
    fn start(mode: &str) -> Self {
        use std::io::BufRead;
        use std::process::{Command, Stdio};
        assert!(linux::is_real_root(), "isolated host-root lane required");
        let executable = std::env::var_os("HOLDER_MEMORY_FIXTURE")
            .or_else(|| option_env!("HOLDER_MEMORY_FIXTURE").map(std::ffi::OsString::from))
            .expect("run the packaged native C fixture, or supply HOLDER_MEMORY_FIXTURE");
        let root = std::env::temp_dir().join(format!("holder-memory-{}-{}",
            std::process::id(), linux::boot_time_ns().unwrap()));
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("candidate"), [0u8; 4096]).unwrap();
        std::fs::write(root.join("candidate.negative"), [0u8; 4096]).unwrap();
        std::fs::write(root.join("unmapped"), [0u8; 4096]).unwrap();
        let mut child = Command::new(executable).args([mode]).arg(root.join("candidate"))
            .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let input = child.stdin.take();
        let output = child.stdout.take().unwrap();
        // Install ownership before any protocol assertions can unwind. Closing
        // stdin releases clone/vfork children; their owner waits/reaps them.
        let mut fixture = Self { child, input, output: std::io::BufReader::new(output),
            root, parent: 0, member: 0, members: Vec::new(), negative_slot: None,
            generations: Vec::new(), pidfds: Vec::new() };
        let mut line = String::new();
        assert_ne!(fixture.output.read_line(&mut line).unwrap(), 0);
        let fields = line.split_whitespace().collect::<Vec<_>>();
        assert_eq!(fields.len(), 3, "{line}");
        assert_eq!(fields[0], "READY");
        fixture.parent = fields[1].parse().unwrap();
        fixture.member = fields[2].parse().unwrap();
        assert_eq!(fixture.parent, fixture.child.id());
        assert_ne!(fixture.parent, fixture.member);
        let mut pinned = vec![fixture.parent, fixture.member];
        if matches!(mode, "many-clone" | "member-exit") {
            line.clear();
            assert_ne!(fixture.output.read_line(&mut line).unwrap(), 0);
            let mut fields = line.split_whitespace();
            assert_eq!(fields.next(), Some(if mode == "member-exit" { "SURVIVORS" } else { "MEMBERS" }));
            fixture.members = fields.map(|pid| pid.parse::<u32>().unwrap()).collect();
            assert_eq!(fixture.members.len(), if mode == "member-exit" { 2 } else { 32 });
            assert_eq!(fixture.members[0], fixture.member);
            pinned = std::iter::once(fixture.parent).chain(fixture.members.iter().copied()).collect();
        }
        if mode == "member-exit" {
            line.clear();
            assert_ne!(fixture.output.read_line(&mut line).unwrap(), 0);
            let fields = line.split_whitespace().collect::<Vec<_>>();
            assert_eq!(fields.len(), 2);
            assert_eq!(fields[0], "SLOT");
            let slot = fields[1].parse::<u32>().unwrap();
            assert!(slot >= 3);
            fixture.negative_slot = Some(slot);
        }
        for pid in pinned {
            let generation = process::process(pid).unwrap();
            let pidfd = if (matches!(mode, "threads" | "large-threads" | "split-fs-threads") && pid == fixture.member)
                || (mode == "member-exit" && pid != fixture.parent) {
                linux::pin_task(pid).unwrap()
            } else { linux::pin_process(pid).unwrap() };
            assert!(process::process(pid).unwrap().same_identity(&generation));
            fixture.generations.push(generation);
            fixture.pidfds.push(pidfd);
        }
        fixture
    }

    fn seal(&self) {
        for (generation, pidfd) in self.generations.iter().zip(&self.pidfds) {
            assert!(!linux::pidfd_terminated(pidfd).unwrap());
            assert!(process::process(generation.pid).unwrap().same_identity(generation));
        }
    }

    fn sharing(&self, expected: bool) {
        self.seal();
        assert_eq!(linux::same_memory_space(self.parent, self.member).unwrap(), expected);
        assert_eq!(linux::same_memory_space(self.member, self.parent).unwrap(), expected);
        self.seal();
    }

    fn replace_mapping(&mut self) {
        use std::io::{BufRead, Write};
        self.input.as_mut().unwrap().write_all(b"r").unwrap();
        self.input.as_mut().unwrap().flush().unwrap();
        let mut line = String::new();
        assert_ne!(self.output.read_line(&mut line).unwrap(), 0);
        assert_eq!(line, "REMAPPED\n");
    }

    fn exec_foreign_member(&mut self) {
        use std::io::{BufRead, Write};
        assert_eq!(self.members.len(), 32);
        self.input.as_mut().unwrap().write_all(b"e").unwrap();
        self.input.as_mut().unwrap().flush().unwrap();
        let mut line = String::new();
        assert_ne!(self.output.read_line(&mut line).unwrap(), 0);
        assert_eq!(line, "EXECUTED\n");
    }

    fn exit_member(&mut self) {
        use std::io::{BufRead, Write};
        assert_eq!(self.members.len(), 2);
        self.input.as_mut().unwrap().write_all(b"n").unwrap();
        self.input.as_mut().unwrap().flush().unwrap();
        let mut line = String::new();
        assert_ne!(self.output.read_line(&mut line).unwrap(), 0);
        assert_eq!(line, "MEMBER-EXIT\n");
    }

    fn close_negative_slot(&mut self) {
        use std::io::{BufRead, Write};
        assert!(self.negative_slot.is_some());
        self.input.as_mut().unwrap().write_all(b"c").unwrap();
        self.input.as_mut().unwrap().flush().unwrap();
        let mut line = String::new();
        assert_ne!(self.output.read_line(&mut line).unwrap(), 0);
        assert_eq!(line, "CLOSED\n");
    }

    fn finish(mut self) {
        self.input.take();
        assert!(self.child.wait().unwrap().success(), "owned fixture must reap its child successfully");
        for pidfd in &self.pidfds {
            assert!(linux::pidfd_terminated(pidfd).unwrap(),
                "retained native generations must attest owned child/task cleanup");
        }
    }
}

impl Drop for MemoryFixture {
    fn drop(&mut self) {
        self.input.take();
        // The native helper has a 40-second watchdog; its owned child has a
        // 35-second watchdog and parent-death SIGKILL. Never signal a guessed PID.
        let _ = self.child.wait();
        let _ = std::fs::remove_file(self.root.join("candidate"));
        let _ = std::fs::remove_file(self.root.join("candidate.negative"));
        let _ = std::fs::remove_file(self.root.join("unmapped"));
        let _ = std::fs::remove_dir(&self.root);
    }
}

#[test]
#[ignore = "isolated host-root Linux: actual KCMP_VM, pidfs; 60s/512M/2048 tasks/NOFILE 524288; serial"]
fn actual_kcmp_vm_clone_vfork_and_nonsharing_fork_exec_controls() {
    for (mode, shared) in [("clone", true), ("vfork", true), ("fork", false), ("exec", false)] {
        let fixture = MemoryFixture::start(mode);
        fixture.sharing(shared);
        fixture.finish();
    }
}

fn memory_class_case(mode: &str, shared: bool) {
    use std::os::unix::fs::MetadataExt;
    use std::rc::Rc;
    use std::time::{Duration, Instant};
    let fixture = MemoryFixture::start(mode);
    fixture.sharing(shared);
    let candidate = std::fs::metadata(fixture.root.join("candidate")).unwrap();
    let identity = (candidate.dev(), candidate.ino());
    let deadline = Instant::now() + Duration::from_secs(30);
    scopes::memory_class_work(true);
    let charged = Rc::new(std::cell::Cell::new(0usize));
    let classes = scopes::MemoryClasses::with_budget(Rc::clone(&charged), 1048576);
    let mut parent = scopes::ProcessScope::discover(fixture.parent, deadline).unwrap();
    parent.use_memory_classes(Rc::clone(&classes)).unwrap();
    let mut processes = vec![parent];
    if !matches!(mode, "threads" | "large-threads" | "split-fs-threads") {
        let mut member = scopes::ProcessScope::discover(fixture.member, deadline).unwrap();
        member.use_memory_classes(Rc::clone(&classes)).unwrap();
        processes.push(member);
    } else {
        let expected = if mode == "large-threads" { 129 } else { 9 };
        assert_eq!(processes[0].tasks.len(), expected, "all owned native threads must be discovered");
    }
    let phases = processes.iter().map(|process| process.resource_phase(deadline).unwrap())
        .collect::<Vec<_>>();
    scopes::mapping_qualification_work(true);
    let mut references = Vec::new();
    for process in &processes {
        for index in 0..process.tasks.len() {
            let before = charged.get();
            let captured = process.collect_resources(index, deadline, None).unwrap()
                .expect("ready owned task cannot be silently absent");
            let delta = charged.get() - before;
            assert_eq!(delta, if shared && !references.is_empty() { 0 } else { captured.mappings.len() },
                "capture reserves physical mapping pins once, before classification");
            assert!(captured.mappings.iter().any(|(_, held)| held.identity == identity),
                "every task context must retain the candidate mapping, including shared aliases");
            // This is the collector's initial-map classification surface: stable
            // cached maps are caller-classified, not re-issued as repair callbacks.
            let candidate_negative = captured.mappings.iter().try_for_each(|(_, held)| {
                scopes::qualify_object(held)?;
                if held.identity == identity {
                    Err(std::io::Error::other("candidate mapping HOLD"))
                } else { Ok(()) }
            });
            assert!(candidate_negative.is_err(), "candidate-positive must never become native-negative");
            captured.qualify_retained(deadline).unwrap();
            references.push((process, index, captured));
        }
    }
    assert!(references.len() >= 2);
    let first = &references[0].2;
    if mode == "large-threads" {
        let qualified = scopes::mapping_qualification_work(false);
        assert_eq!(qualified, first.mappings.len(),
            "initial aliases qualify each physical mapping pin exactly once");
        for (_, _, captured) in &references {
            captured.qualify_retained(deadline).unwrap();
        }
        assert_eq!(scopes::mapping_qualification_work(false), qualified,
            "retained alias qualification cannot repeat physical map qualification");
    }
    let first_task = &references[0].0.tasks[references[0].1];
    let context = first.mapping_context(first_task, deadline).unwrap();
    assert!(context.covers(first_task, first, deadline).unwrap(),
        "a retained task must authenticate its own sealed mapping context");
    for (process, index, captured) in references.iter().skip(1) {
        assert_eq!(Rc::ptr_eq(&first.mappings, &captured.mappings), shared,
            "native mm identity alone decides physical snapshot reuse");
        let task = &process.tasks[*index];
        let same_fs = matches!(mode, "clone-shared-fs" | "threads" | "large-threads")
            || (mode == "split-fs-threads" && task.identity.pid != fixture.member);
        assert_eq!(context.covers(task, captured, deadline).unwrap(), shared && same_fs,
            "context proof reuse requires native MM and FS plus retained root/namespace/UID seals");
    }
    for (process, index, captured) in &references {
        assert!(process.task_present(*index, deadline).unwrap());
        process.recheck_resources(*index, captured, deadline, None).unwrap();
        captured.qualify_retained(deadline).unwrap();
    }
    for process in &processes {
        process.finish_resource_phase(references.iter()
            .filter(|(owner, _, _)| std::ptr::eq(*owner, process))
            .map(|(_, index, captured)| (*index, captured)), deadline, None).unwrap();
    }
    classes.recheck(deadline).unwrap();
    if mode == "large-threads" {
        let count = references.len();
        let (members, comparisons) = scopes::memory_class_work(false);
        assert!(members > 0 && comparisons > 0, "count actual native memory-class work");
        assert!(members <= 80 * count,
            "native membership work must be linear: tasks={count}, validations={members}");
        assert!(comparisons <= 30 * count,
            "native KCMP_VM work must be linear: tasks={count}, comparisons={comparisons}");
    }
    fixture.seal();
    drop(references);
    drop(phases);
    drop(processes);
    fixture.finish();
}

#[test]
#[ignore = "isolated host-root Linux: KCMP_VM/KCMP_FILES, pidfs, pidfd_getfd, map_files; 60s/512M/2048 tasks/NOFILE 524288; serial"]
fn actual_memory_classes_share_clone_vfork_but_not_fork_or_exec() {
    for (mode, shared) in [("clone", true), ("vfork", true), ("fork", false), ("exec", false)] {
        memory_class_case(mode, shared);
    }
}

#[test]
#[ignore = "isolated host-root Linux: KCMP_VM/KCMP_FILES, pidfs, pidfd_getfd, map_files; 60s/512M/2048 tasks/NOFILE 524288; serial"]
fn actual_memory_class_threads_capture_once_keep_every_candidate_context() {
    memory_class_case("threads", true);
}

#[test]
#[ignore = "isolated host-root Linux: KCMP_VM/KCMP_FILES, pidfs, pidfd_getfd, map_files; 60s/512M/2048 tasks/NOFILE 524288; serial"]
fn actual_large_memory_class_native_membership_work_is_linear() {
    memory_class_case("large-threads", true);
}

#[test]
#[ignore = "isolated host-root Linux: KCMP_VM/KCMP_FILES, pidfs, pidfd_getfd, map_files; 60s/512M/2048 tasks/NOFILE 524288; serial"]
fn actual_failed_mapping_capture_keeps_transaction_budget_reserved() {
    use std::{cell::{Cell, RefCell}, rc::Rc, time::{Duration, Instant}};
    struct Hook;
    impl Drop for Hook {
        fn drop(&mut self) { scopes::descriptor_capture_hook(None); }
    }
    let fixture = Rc::new(RefCell::new(MemoryFixture::start("clone")));
    let other = MemoryFixture::start("fork");
    let deadline = Instant::now() + Duration::from_secs(30);
    let charged = Rc::new(Cell::new(0usize));
    let pid = fixture.borrow().parent;
    let mut process = scopes::ProcessScope::discover(pid, deadline).unwrap();
    process.use_memory_classes(scopes::MemoryClasses::with_budget(Rc::clone(&charged), 1048576)).unwrap();
    let index = process.tasks.iter().position(|task| task.identity.pid == pid).unwrap();
    let fired = Rc::new(Cell::new(false));
    let hook_fired = Rc::clone(&fired);
    let hook_fixture = Rc::clone(&fixture);
    let hook_charged = Rc::clone(&charged);
    scopes::descriptor_capture_hook(Some(Box::new(move |stage| {
        if matches!(stage, scopes::DescriptorCaptureStage::MappingRetained(tid) if tid == pid)
            && !hook_fired.replace(true) {
            assert!(hook_charged.get() > 0, "reserve map pins before publishing retained snapshot");
            hook_fixture.borrow_mut().replace_mapping();
        }
    })));
    let hook = Hook;
    assert!(process.collect_resources(index, deadline, None).is_err(),
        "strict capture must reject actual candidate-range replacement after initial retention");
    assert!(fired.get());
    let retained_charge = charged.get();
    assert!(retained_charge > 0, "failed References construction cannot refund retained native pins");
    drop(hook);
    let mut independent = scopes::ProcessScope::discover(other.parent, deadline).unwrap();
    independent.use_memory_classes(scopes::MemoryClasses::with_budget(
        Rc::clone(&charged), retained_charge)).unwrap();
    let index = independent.tasks.iter().position(|task| task.identity.pid == other.parent).unwrap();
    assert!(independent.collect_resources(index, deadline, None).is_err(),
        "independent mm cannot retain another map pin past the same transaction budget");
    assert_eq!(charged.get(), retained_charge, "budget rejection must not over-reserve");
    fixture.borrow().seal();
    other.seal();
    drop(independent);
    drop(process);
    Rc::try_unwrap(fixture).ok().unwrap().into_inner().finish();
    other.finish();
}

#[test]
#[ignore = "isolated host-root Linux: actual KCMP_FS/KCMP_VM, pidfs and unshare(CLONE_FS); 60s/512M/2048 tasks/NOFILE 524288; serial"]
fn actual_kcmp_fs_shared_vm_does_not_imply_shared_filesystem_context() {
    for (mode, same_mm, same_fs) in [
        ("clone-shared-fs", true, true),
        ("clone-split-fs", true, false),
        ("threads", true, true),
        ("split-fs-threads", true, false),
        ("fork", false, false),
    ] {
        let fixture = MemoryFixture::start(mode);
        fixture.sharing(same_mm);
        fixture.seal();
        assert_eq!(linux::same_filesystem_context(fixture.parent, fixture.member).unwrap(), same_fs,
            "KCMP_FS must distinguish actual kernel contexts for {mode}");
        assert_eq!(linux::same_filesystem_context(fixture.member, fixture.parent).unwrap(), same_fs);
        fixture.seal();
        fixture.finish();
    }
}

#[test]
#[ignore = "isolated host-root Linux: KCMP_FS/KCMP_VM/KCMP_FILES, pidfs, pidfd_getfd, map_files and unshare(CLONE_FS); 60s/512M/2048 tasks/NOFILE 524288; serial"]
fn actual_split_filesystem_contexts_keep_every_shared_mapping_candidate() {
    memory_class_case("clone-shared-fs", true);
    memory_class_case("clone-split-fs", true);
    memory_class_case("split-fs-threads", true);
}

#[test]
#[ignore = "isolated host-root Linux: KCMP_VM/KCMP_FILES, pidfs, pidfd_getfd, map_files and owned cross-TGID clone/exec; 60s/512M/2048 tasks/NOFILE 524288; serial"]
fn actual_cross_process_memory_class_closure_is_linear_and_foreign_exec_holds() {
    use std::{os::unix::fs::MetadataExt, rc::Rc, time::{Duration, Instant}};
    let mut fixture = MemoryFixture::start("many-clone");
    fixture.seal();
    let deadline = Instant::now() + Duration::from_secs(30);
    let classes = scopes::MemoryClasses::new();
    let mut processes = Vec::new();
    for pid in std::iter::once(fixture.parent).chain(fixture.members.iter().copied()) {
        let mut process = scopes::ProcessScope::discover(pid, deadline).unwrap();
        assert_eq!(process.tasks.len(), 1, "each actual CLONE_VM member owns a distinct TGID");
        process.use_memory_classes(Rc::clone(&classes)).unwrap();
        processes.push(process);
    }
    let count = processes.len();
    assert_eq!(count, 33);
    let phases = processes.iter().map(|process| process.resource_phase(deadline).unwrap())
        .collect::<Vec<_>>();
    let references = processes.iter().map(|process|
        process.collect_resources(0, deadline, None).unwrap().unwrap()).collect::<Vec<_>>();
    let candidate = std::fs::metadata(fixture.root.join("candidate")).unwrap();
    let candidate = (candidate.dev(), candidate.ino());
    let candidate_veto = |_: &scopes::TaskScope, held: &scopes::Held,
        kind: scopes::ResourceKind, _: bool| -> std::io::Result<()> {
        scopes::qualify_object(held)?;
        if matches!(kind, scopes::ResourceKind::Map) && held.identity == candidate {
            return Err(std::io::Error::other("owned candidate mapping HOLD"));
        }
        Ok(())
    };
    for (process, captured) in processes.iter().zip(&references) {
        assert!(Rc::ptr_eq(&references[0].mappings, &captured.mappings));
        let held = captured.mappings.iter().find(|(_, held)| held.identity == candidate)
            .expect("every distinct process retains the candidate-positive shared mapping");
        assert_eq!(candidate_veto(&process.tasks[0], &held.1, scopes::ResourceKind::Map, false)
            .unwrap_err().to_string(), "owned candidate mapping HOLD");
        process.finish_resource_phase(std::iter::once((0, captured)), deadline, None).unwrap();
    }
    drop(phases);
    scopes::memory_class_work(true);
    for process in &processes { process.recheck(deadline).unwrap(); }
    let (members, comparisons) = scopes::memory_class_work(true);
    assert!(members > 0 && comparisons > 0);
    assert!(members <= 4 * count && comparisons <= count,
        "local closures must visit only owned aliases: scopes={count}, members={members}, kcmp={comparisons}");
    classes.recheck(deadline).unwrap();
    let (members, comparisons) = scopes::memory_class_work(false);
    assert!(members > 0 && comparisons > 0);
    assert!(members <= 4 * count && comparisons <= count,
        "one transaction-wide closure must be linear: scopes={count}, members={members}, kcmp={comparisons}");
    fixture.exec_foreign_member();
    processes[0].recheck(deadline).unwrap();
    assert!(processes.last().unwrap().recheck(deadline).is_err(),
        "the execing foreign process cannot discharge its old shared-mm membership");
    assert!(classes.recheck(deadline).is_err(),
        "global closure must reject a retained foreign alias that execed out of the class");
    for (process, captured) in processes.iter().zip(&references) {
        let held = captured.mappings.iter().find(|(_, held)| held.identity == candidate)
            .expect("foreign exec cannot erase any previously retained candidate-positive");
        assert_eq!(candidate_veto(&process.tasks[0], &held.1, scopes::ResourceKind::Map, false)
            .unwrap_err().to_string(), "owned candidate mapping HOLD");
        captured.qualify_retained(deadline).unwrap();
    }
    fixture.seal();
    drop(references);
    drop(processes);
    drop(classes);
    fixture.finish();
}

#[test]
#[ignore = "isolated host-root Linux: PIDFD_THREAD terminal readiness, KCMP_VM/KCMP_FILES, pidfd_getfd, map_files and actual non-leader pthread cancellation; 60s/512M/2048 tasks/NOFILE 524288; serial"]
fn actual_departed_memory_class_representative_hands_off_to_live_candidate_survivors() {
    use std::{os::unix::fs::MetadataExt, rc::Rc, time::{Duration, Instant}};
    let mut fixture = MemoryFixture::start("member-exit");
    let deadline = Instant::now() + Duration::from_secs(30);
    let departing = fixture.members[1];
    let representative = linux::pin_task(departing).unwrap();
    let group = linux::pin_process(fixture.parent).unwrap();
    let classes = scopes::MemoryClasses::new();
    let mut process = scopes::ProcessScope::discover(fixture.parent, deadline).unwrap();
    process.use_memory_classes(Rc::clone(&classes)).unwrap();
    assert_eq!(process.tasks.len(), 3, "leader and both acknowledged native pthread survivors");
    let phase = process.resource_phase(deadline).unwrap();
    let first = process.tasks.iter().position(|task| task.identity.pid == departing).unwrap();
    let original = process.collect_resources(first, deadline, None).unwrap().unwrap();
    let references = (0..process.tasks.len()).map(|index|
        process.collect_resources(index, deadline, None).unwrap().unwrap()).collect::<Vec<_>>();
    let metadata = std::fs::metadata(fixture.root.join("candidate")).unwrap();
    let candidate = (metadata.dev(), metadata.ino());
    for captured in &references {
        assert!(Rc::ptr_eq(&references[0].mappings, &captured.mappings));
        assert!(captured.mappings.iter().any(|(_, held)| held.identity == candidate));
        captured.qualify_retained(deadline).unwrap();
    }
    process.finish_resource_phase(references.iter().enumerate(), deadline, None).unwrap();
    classes.recheck(deadline).unwrap();
    drop(phase);
    fixture.exit_member();
    while !linux::pidfd_terminated(&representative).unwrap() {
        assert!(Instant::now() < deadline, "owned non-leader must reach native terminal readiness");
        std::thread::yield_now();
    }
    assert!(!linux::pidfd_terminated(&group).unwrap(),
        "representative exit must not be confused with whole-group termination");
    for (generation, pidfd) in fixture.generations.iter().zip(&fixture.pidfds) {
        assert_eq!(linux::pidfd_terminated(pidfd).unwrap(), generation.pid == departing);
        if generation.pid != departing {
            assert!(process::process(generation.pid).unwrap().same_identity(generation));
        }
    }
    assert!(linux::same_memory_space(fixture.parent, fixture.member).unwrap(),
        "the actual leader and surviving non-leader still share the retained mm");
    process.recheck(deadline).unwrap();
    classes.recheck(deadline).unwrap();
    let phase = process.resource_phase(deadline).unwrap();
    let mut survivors = Vec::new();
    for (index, task) in process.tasks.iter().enumerate() {
        if task.identity.pid == departing {
            assert!(!process.task_present(index, deadline).unwrap());
            assert!(process.task_departed(index, deadline).unwrap(),
                "representative departure needs native task proof, not whole-group liveness");
            continue;
        }
        assert!(process.task_present(index, deadline).unwrap());
        let captured = process.collect_resources(index, deadline, None).unwrap()
            .expect("live survivor's resources cannot disappear with departed representative");
        assert!(Rc::ptr_eq(&references[0].mappings, &captured.mappings),
            "representative handoff retains the same physical candidate pins");
        process.recheck_resources(index, &captured, deadline, None).unwrap();
        survivors.push((index, captured));
    }
    assert_eq!(survivors.len(), 2);
    process.finish_resource_phase(survivors.iter().map(|(index, captured)| (*index, captured)),
        deadline, None).unwrap();
    classes.recheck(deadline).unwrap();
    for captured in std::iter::once(&original).chain(references.iter())
        .chain(survivors.iter().map(|(_, captured)| captured)) {
        let held = &captured.mappings.iter().find(|(_, held)| held.identity == candidate)
            .expect("departed representative must not erase old or current candidate-positive pins").1;
        scopes::qualify_object(held).unwrap();
        let veto: std::io::Result<()> = if held.identity == candidate {
            Err(std::io::Error::other("owned survivor candidate mapping HOLD"))
        } else { Ok(()) };
        assert_eq!(veto.unwrap_err().to_string(), "owned survivor candidate mapping HOLD");
        captured.qualify_retained(deadline).unwrap();
    }
    drop(phase);
    drop(survivors);
    drop(references);
    drop(original);
    drop(process);
    drop(classes);
    fixture.finish();
    assert!(linux::pidfd_terminated(&group).unwrap());
}

#[test]
#[ignore = "isolated host-root Linux: PIDFD_THREAD, actual KCMP_VM, KCMP_FILES, pidfd_getfd, map_files and non-leader pthread cancellation; 60s/512M/2048 tasks/NOFILE 524288; serial"]
fn actual_memory_class_admission_recovers_only_native_proven_representative_departure() {
    use std::{cell::{Cell, RefCell}, os::unix::fs::MetadataExt, rc::Rc, time::{Duration, Instant}};
    struct Hook;
    impl Drop for Hook {
        fn drop(&mut self) { scopes::descriptor_capture_hook(None); }
    }
    let fixture = Rc::new(RefCell::new(MemoryFixture::start("member-exit")));
    let pid = fixture.borrow().parent;
    let departing = fixture.borrow().members[1];
    let survivor = fixture.borrow().member;
    let deadline = Instant::now() + Duration::from_secs(30);
    let representative = Rc::new(linux::pin_task(departing).unwrap());
    let group = linux::pin_process(pid).unwrap();
    let mut process = scopes::ProcessScope::discover(pid, deadline).unwrap();
    assert_eq!(process.tasks.len(), 3, "all tasks must be enrolled before the injected departure");
    let classes = scopes::MemoryClasses::new();
    process.use_memory_classes(Rc::clone(&classes)).unwrap();
    let phase = process.resource_phase(deadline).unwrap();
    let original_index = process.tasks.iter().position(|task| task.identity.pid == departing).unwrap();
    let old = process.collect_resources(original_index, deadline, None).unwrap().unwrap();
    let metadata = std::fs::metadata(fixture.borrow().root.join("candidate")).unwrap();
    let candidate = (metadata.dev(), metadata.ino());
    assert!(old.mappings.iter().any(|(_, held)| held.identity == candidate),
        "retain the representative's real candidate-positive snapshot before the race");
    let fired = Rc::new(Cell::new(false));
    let comparisons = Rc::new(Cell::new(0usize));
    let hook_fired = Rc::clone(&fired);
    let hook_comparisons = Rc::clone(&comparisons);
    let hook_fixture = Rc::clone(&fixture);
    let hook_representative = Rc::clone(&representative);
    scopes::descriptor_capture_hook(Some(Box::new(move |stage| {
        if let scopes::DescriptorCaptureStage::MemoryComparison(first, second) = stage {
            hook_comparisons.set(hook_comparisons.get() + 1);
            if ((first == departing && second == survivor) || (first == survivor && second == departing))
                && !hook_fired.replace(true) {
                hook_fixture.borrow_mut().exit_member();
                while !linux::pidfd_terminated(&*hook_representative).unwrap() {
                    assert!(Instant::now() < deadline, "owned non-leader must become native-terminal");
                    std::thread::yield_now();
                }
                match linux::same_memory_space(departing, survivor) {
                    Ok(false) => (),
                    Err(error) if error.raw_os_error() == Some(3) => (),
                    other => panic!("departed native representative must compare false or ESRCH: {other:?}"),
                }
            }
        }
    })));
    let hook = Hook;
    let first_index = process.tasks.iter().position(|task| task.identity.pid == survivor).unwrap();
    let first_survivor = process.collect_resources(first_index, deadline, None).unwrap()
        .expect("native-proven representative departure permits independent survivor capture");
    assert!(fired.get(), "inject departure immediately before a real admission comparison");
    assert!(comparisons.get() <= 3 * process.tasks.len() + 3,
        "representative-departure admission repair must remain bounded");
    drop(hook);
    assert!(linux::pidfd_terminated(&*representative).unwrap());
    assert!(!linux::pidfd_terminated(&group).unwrap());
    process.recheck(deadline).unwrap();
    classes.recheck(deadline).unwrap();
    let mut survivors = vec![(first_index, first_survivor)];
    for (index, task) in process.tasks.iter().enumerate() {
        if task.identity.pid == departing {
            assert!(process.task_departed(index, deadline).unwrap());
            continue;
        }
        if task.identity.pid == survivor {
            process.recheck_resources(index, &survivors[0].1, deadline, None).unwrap();
            continue;
        }
        let captured = process.collect_resources(index, deadline, None).unwrap()
            .expect("authenticated live survivor still owns its resources after admission repair");
        let held = &captured.mappings.iter().find(|(_, held)| held.identity == candidate)
            .expect("admission repair cannot erase an actual survivor candidate-positive").1;
        scopes::qualify_object(held).unwrap();
        process.recheck_resources(index, &captured, deadline, None).unwrap();
        survivors.push((index, captured));
    }
    assert_eq!(survivors.len(), 2);
    assert!(Rc::ptr_eq(&survivors[0].1.mappings, &survivors[1].1.mappings));
    for captured in std::iter::once(&old).chain(survivors.iter().map(|(_, captured)| captured)) {
        let held = &captured.mappings.iter().find(|(_, held)| held.identity == candidate)
            .expect("native admission repair cannot forget any old/current candidate-positive").1;
        scopes::qualify_object(held).unwrap();
        captured.qualify_retained(deadline).unwrap();
    }
    process.finish_resource_phase(survivors.iter().map(|(index, captured)| (*index, captured)),
        deadline, None).unwrap();
    classes.recheck(deadline).unwrap();
    drop(phase);
    drop(survivors);
    drop(old);
    drop(process);
    drop(classes);
    Rc::try_unwrap(fixture).ok().unwrap().into_inner().finish();
    assert!(linux::pidfd_terminated(&group).unwrap());
}

#[test]
#[ignore = "isolated host-root Linux: PIDFD_THREAD, KCMP_VM/KCMP_FILES, pidfd_getfd, map_files and non-leader pthread cancellation; 60s/512M/2048 tasks/NOFILE 524288; serial"]
fn actual_departed_representative_missing_fd_repair_closes_survivors_and_keeps_map_veto() {
    use std::{cell::{Cell, RefCell}, collections::BTreeSet, os::unix::fs::MetadataExt,
        rc::Rc, time::{Duration, Instant}};
    struct Hook;
    impl Drop for Hook {
        fn drop(&mut self) { scopes::descriptor_capture_hook(None); }
    }
    for positive in [false, true] {
        let fixture = Rc::new(RefCell::new(MemoryFixture::start("member-exit")));
        let pid = fixture.borrow().parent;
        let departing = fixture.borrow().members[1];
        let survivor = fixture.borrow().member;
        let slot = fixture.borrow().negative_slot.unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        let representative = linux::pin_task(departing).unwrap();
        let group = linux::pin_process(pid).unwrap();
        let classes = scopes::MemoryClasses::new();
        let mut process = scopes::ProcessScope::discover(pid, deadline).unwrap();
        process.use_memory_classes(Rc::clone(&classes)).unwrap();
        let original_index = process.tasks.iter().position(|task| task.identity.pid == departing).unwrap();
        let index = process.tasks.iter().position(|task| task.identity.pid == survivor).unwrap();
        let phase = process.resource_phase(deadline).unwrap();
        let old = process.collect_resources(original_index, deadline, None).unwrap().unwrap();
        assert!(old.descriptors.iter().any(|(fd, _)| *fd == slot));
        process.finish_resource_phase(std::iter::once((original_index, &old)), deadline, None).unwrap();
        classes.recheck(deadline).unwrap();
        drop(phase);
        let mapped = std::fs::metadata(fixture.borrow().root.join("candidate")).unwrap();
        let mapped = (mapped.dev(), mapped.ino());
        assert!(old.mappings.iter().any(|(_, held)| held.identity == mapped));
        let requested = std::fs::metadata(fixture.borrow().root.join(
            if positive { "candidate" } else { "unmapped" })).unwrap();
        let requested = (requested.dev(), requested.ino());
        if !positive { assert_ne!(requested, mapped); }
        fixture.borrow_mut().exit_member();
        while !linux::pidfd_terminated(&representative).unwrap() {
            assert!(Instant::now() < deadline, "non-leader must reach owned native terminal state");
            std::thread::yield_now();
        }
        assert!(!linux::pidfd_terminated(&group).unwrap());
        assert!(process.task_departed(original_index, deadline).unwrap());
        let phase = process.resource_phase(deadline).unwrap();
        let fired = Rc::new(Cell::new(false));
        let missing = Rc::new(Cell::new(false));
        let hook_fired = Rc::clone(&fired);
        let hook_missing = Rc::clone(&missing);
        let hook_fixture = Rc::clone(&fixture);
        scopes::descriptor_capture_hook(Some(Box::new(move |stage| {
            match stage {
                scopes::DescriptorCaptureStage::BeforePin(tid, fd)
                    if tid == survivor && fd == slot && !hook_fired.replace(true) => {
                    hook_fixture.borrow_mut().close_negative_slot();
                }
                scopes::DescriptorCaptureStage::Missing(tid, fd) if tid == survivor && fd == slot => {
                    hook_missing.set(true);
                }
                _ => (),
            }
        })));
        let hook = Hook;
        let covered = RefCell::new(BTreeSet::new());
        let candidate_seen = Cell::new(false);
        let mut negative = |task: &scopes::TaskScope, held: &scopes::Held,
            _: scopes::ResourceKind, _: bool| -> std::io::Result<()> {
            scopes::qualify_object(held)?;
            covered.borrow_mut().insert(task.identity.pid);
            if held.identity == requested {
                candidate_seen.set(true);
                return Err(std::io::Error::other("owned mapped candidate veto during closing repair"));
            }
            Ok(())
        };
        let result = process.collect_resources(index, deadline, Some(&mut negative));
        assert!(fired.get() && missing.get(),
            "close the real owned FD after enumeration and observe actual missing-before-pin");
        drop(hook);
        if positive {
            assert!(result.is_err(), "actual mapped candidate must veto process-closing repair");
            assert!(candidate_seen.get(), "positive must come from actual native candidate identity");
        } else {
            let captured = result.unwrap().expect("live survivor cannot become an empty departed slot");
            assert!(!candidate_seen.get());
            assert!(captured.closing_context_pin_count() > 0,
                "exercise actual full-process closing witness and final survivor inventory check");
            for tid in [pid, survivor] {
                assert!(covered.borrow().contains(&tid), "closing proof covers every live survivor");
            }
            process.recheck_resources(index, &captured, deadline, Some(&mut negative)).unwrap();
            process.finish_resource_phase(std::iter::once((index, &captured)), deadline,
                Some(&mut negative)).unwrap();
            classes.recheck(deadline).unwrap();
            captured.qualify_retained(deadline).unwrap();
        }
        assert!(old.mappings.iter().any(|(_, held)| held.identity == mapped),
            "neither missing FD nor departed representative may erase prior candidate-positive pins");
        old.qualify_retained(deadline).unwrap();
        assert!(!linux::pidfd_terminated(&group).unwrap());
        drop(phase);
        drop(old);
        drop(process);
        drop(classes);
        Rc::try_unwrap(fixture).ok().unwrap().into_inner().finish();
        assert!(linux::pidfd_terminated(&group).unwrap());
    }
}
