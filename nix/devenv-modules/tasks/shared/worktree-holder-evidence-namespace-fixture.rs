//! Compiled only into the exported mounted test runner, never the server RLIB.
use std::fs::File;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use super::{mounts, objects, CandidateView};
use worktree_holder_proc::scopes::ProcessScope;

const TEST: &str = "candidates::tests::jailed_namespace_outside_candidate_bind_matches_oracle_without_admin";
const CAPS: &str = "CAP_DAC_READ_SEARCH CAP_SYS_PTRACE CAP_CHECKPOINT_RESTORE CAP_NET_ADMIN";
const CAP_BITS: u64 = (1 << 2) | (1 << 12) | (1 << 19) | (1 << 40);

fn assert_profile() {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    for name in ["CapEff:", "CapPrm:", "CapBnd:"] {
        let value = status.lines().find_map(|line| line.strip_prefix(name)).unwrap();
        assert_eq!(u64::from_str_radix(value.trim(), 16).unwrap(), CAP_BITS,
            "probe must have exactly the intended production capability set");
    }
    assert_eq!(status.lines().find_map(|line| line.strip_prefix("NoNewPrivs:")).unwrap().trim(), "1");
    assert_eq!(CAP_BITS & (1 << 21), 0, "CAP_SYS_ADMIN must be absent");
}

fn probe() {
    assert_profile();
    let pid: u32 = std::env::var("HOLDER_NAMESPACE_PID").unwrap().parse().unwrap();
    let root = PathBuf::from(std::env::var_os("HOLDER_NAMESPACE_ROOT").unwrap());
    let oracle_path = PathBuf::from(std::env::var_os("HOLDER_NAMESPACE_ORACLE").unwrap());
    let outside = root.join("outside");
    let jail = root.join("jail");
    let candidate = root.join("candidate");
    let deadline = Instant::now() + Duration::from_secs(20);
    let process = ProcessScope::discover(pid, deadline).unwrap();
    assert_eq!(process.tasks.len(), 1, "only the jailed keeper task may remain");
    let task = &process.tasks[0];
    assert_eq!(task.identity.pid, pid);
    let pins = process.collect_resources(0, deadline, None).unwrap().unwrap();
    assert_eq!(pins.descriptors.len(), 3, "keeper must not retain an outside source FD");
    let host_jail = File::open(&jail).unwrap();
    let expected_root = objects::identity(&host_jail).unwrap();
    assert_eq!(objects::identity(&pins.root.as_ref().unwrap().file).unwrap(), expected_root);
    assert_eq!(objects::identity(&pins.cwd.as_ref().unwrap().file).unwrap(), expected_root);
    let expected_exe = objects::identity(&File::open(jail.join("bin/busybox")).unwrap()).unwrap();
    assert_eq!(objects::identity(&pins.exe.as_ref().unwrap().file).unwrap(), expected_exe);
    for (_, mapping) in pins.mappings.iter() {
        assert_eq!(objects::identity(&mapping.file).unwrap(), expected_exe);
    }
    for (number, held) in pins.descriptors.iter() {
        let path = if *number == 0 { jail.join("input") } else { jail.join("output") };
        assert_eq!(objects::identity(&held.file).unwrap(), objects::identity(&File::open(path).unwrap()).unwrap());
    }
    let oracle = mounts::parse(&objects::bounded_text(&oracle_path, 1_048_576).unwrap()).unwrap();
    assert_profile();
    let candidates = super::owned_kernel_test_support::fixture_set(std::slice::from_ref(&candidate));
    assert_profile();
    // This is the production NativeView/NamespaceSnapshot path, not oracle
    // replay or a privileged alternate query. Any kernel refusal fails the test.
    let view = mounts::NativeView::capture(&task.scope, deadline).unwrap();
    let namespace_file = File::open(format!("/proc/self/fd/{}/ns/mnt",
        std::os::fd::AsRawFd::as_raw_fd(&task.scope))).unwrap();
    assert_eq!(view.namespace_id(), super::linux::mount_namespace_id(&namespace_file).unwrap());
    assert_eq!(view.mounts().count(), oracle.len());
    let expected_device = mounts::device_pair(candidates.get(0).identity.dev);
    let mut outside_id = None;
    for actual in view.mounts() {
        let reference = oracle.get(&actual.id).expect("kernel unique/legacy IDs must match oracle explicitly");
        assert_eq!(actual.parent, reference.parent);
        assert_eq!((actual.device_major, actual.device_minor), (reference.device_major, reference.device_minor));
        assert_eq!(actual.root, reference.root);
        assert_eq!(actual.point, reference.point);
        assert_eq!(actual.kind, reference.kind);
        if actual.point == outside {
            assert_eq!((actual.device_major, actual.device_minor), expected_device);
            assert_eq!(actual.root.path().unwrap(), &candidates.scopes[0].location.path);
            outside_id = Some(actual.id);
        }
    }
    let outside_id = outside_id.expect("outside-chroot candidate-source bind MUST be seen");
    // Demonstrate that this is the formerly unsafe filtered case. This text
    // is a test oracle/control only and never feeds production acceptance.
    let filtered = mounts::parse(&objects::bounded_text(format!("/proc/{pid}/mountinfo"), 1_048_576).unwrap()).unwrap();
    assert!(!filtered.contains_key(&outside_id));
    assert!(filtered.len() < oracle.len());
    assert_profile();
    view.recheck(deadline).unwrap();
    let jailed_candidates = super::owned_kernel_test_support::fixture_set(std::slice::from_ref(&jail));
    assert!(jailed_candidates.matches(&pins.root.as_ref().unwrap().file, &task.scope,
        super::protocol::ReferenceKind::Root, deadline).is_err(),
        "stripping a jail prefix must never report its own candidate root as non-holding");
    assert_profile();
    let failure = match CandidateView::from_view(view, &candidates.scopes, deadline) {
        Ok(_) => panic!("jailed-root bridge must veto the outside namespace view"),
        Err(error) => error,
    };
    // This exact source-literal bridge veto cannot disguise EPERM, ENOSYS,
    // an incomplete kernel enumeration, or any other query failure as a pass.
    assert_eq!(failure.kind(), std::io::ErrorKind::Other);
    assert_eq!(failure.to_string(), "mounted root changed or shadowed");
    process.recheck_resources(0, &pins, deadline, None).unwrap();
    process.recheck(deadline).unwrap();
    assert_profile();
}

struct Keeper(Child);
impl Drop for Keeper {
    fn drop(&mut self) { let _ = self.0.kill(); let _ = self.0.wait(); }
}
struct OwnedDirectory(PathBuf);
impl Drop for OwnedDirectory {
    fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
}

pub(super) fn run() {
    match std::env::var("HOLDER_NAMESPACE_PHASE") {
        Ok(phase) if phase == "probe" => { probe(); return; }
        Ok(_) => panic!("unknown controlled namespace fixture phase"),
        Err(std::env::VarError::NotPresent) => (),
        Err(error) => panic!("invalid controlled fixture phase: {error}"),
    }
    let busybox = PathBuf::from(std::env::var_os("HOLDER_NAMESPACE_BUSYBOX").expect("VM must supply static busybox"));
    assert!(busybox.is_absolute() && busybox.is_file());
    let root = std::env::temp_dir().join(format!("holder-namespace-fixture-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let _owned = OwnedDirectory(root.clone());
    let jail = root.join("jail");
    let candidate = root.join("candidate");
    let outside = root.join("outside");
    let oracle = root.join("oracle");
    std::fs::create_dir_all(jail.join("bin")).unwrap();
    std::fs::create_dir(&candidate).unwrap();
    std::fs::create_dir(&outside).unwrap();
    std::fs::copy(busybox, jail.join("bin/busybox")).unwrap();
    std::fs::write(jail.join("input"), b"").unwrap();
    std::fs::write(candidate.join("payload"), b"must remain mounted").unwrap();
    let script = r#"
set -eu
jail=$1
candidate=$2
outside=$3
oracle=$4
mount --bind "$jail" "$jail"
mount --bind "$candidate" "$outside"
cat /proc/self/mountinfo >"$oracle"
cd "$jail"
exec 0<"$jail/input" 1>"$jail/output" 2>&1
exec chroot "$jail" /bin/busybox sleep 300
"#;
    let mut keeper = Keeper(Command::new("unshare")
        .args(["--mount", "--propagation", "private", "sh", "-c", script, "--"])
        .args([&jail, &candidate, &outside, &oracle])
        .stdin(Stdio::null()).spawn().unwrap());
    let pid = keeper.0.id();
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        assert!(keeper.0.try_wait().unwrap().is_none(), "jailed keeper exited during setup");
        if oracle.is_file() {
            if let Ok(root_file) = objects::pin_magic(format!("/proc/{pid}/root")) {
                if objects::identity(&root_file).unwrap() == objects::identity(&File::open(&jail).unwrap()).unwrap()
                    && objects::identity(&objects::pin_magic(format!("/proc/{pid}/exe")).unwrap()).unwrap()
                        == objects::identity(&File::open(jail.join("bin/busybox")).unwrap()).unwrap()
                { break; }
            }
        }
        assert!(Instant::now() < deadline, "jailed keeper did not finish setup");
        std::thread::sleep(Duration::from_millis(10));
    }
    let namespace = File::open(format!("/proc/{pid}/ns/mnt")).unwrap();
    let identity = objects::identity(&namespace).unwrap();
    assert_ne!(identity, objects::identity(&File::open("/proc/self/ns/mnt").unwrap()).unwrap());
    let mut members = Vec::new();
    for leader in worktree_holder_proc::scopes::numbers("/proc", deadline).unwrap() {
        let tasks = match worktree_holder_proc::scopes::numbers(format!("/proc/{leader}/task"), deadline) {
            Ok(tasks) => tasks,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => panic!("namespace fixture membership: {error}"),
        };
        for tid in tasks {
            match File::open(format!("/proc/{leader}/task/{tid}/ns/mnt")) {
                Ok(file) if objects::identity(&file).unwrap() == identity => members.push(tid),
                Ok(_) => (),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
                Err(error) => panic!("namespace fixture member: {error}"),
            }
        }
    }
    assert_eq!(members, vec![pid], "only the jailed keeper may remain in the private namespace");
    let mut command = Command::new("systemd-run");
    command.args(["--quiet", "--wait", "--pipe"])
        .arg(format!("--unit=holder-namespace-probe-{}", std::process::id()));
    for property in [
        "Type=exec", "RuntimeMaxSec=30", "NoNewPrivileges=yes", "RestrictNamespaces=yes",
        "TimeoutStopSec=2", "KillMode=control-group", "MemoryMax=512M", "TasksMax=16",
        "LimitNOFILE=131072", "UMask=0077",
        "LockPersonality=yes", "MemoryDenyWriteExecute=yes", "RestrictAddressFamilies=AF_UNIX",
        "PrivateMounts=no", "PrivateTmp=no", "PrivateUsers=no", "PrivateNetwork=no", "PrivateDevices=no",
        "ProtectSystem=no", "ProtectHome=no", "ProtectProc=default", "ProcSubset=all",
        "SystemCallFilter=~@mount @reboot @swap @module @raw-io setns unshare",
    ] { command.arg(format!("--property={property}")); }
    command.arg(format!("--property=CapabilityBoundingSet={CAPS}"))
        .arg("--setenv=HOLDER_NAMESPACE_PHASE=probe")
        .arg(format!("--setenv=HOLDER_NAMESPACE_PID={pid}"))
        .arg(format!("--setenv=HOLDER_NAMESPACE_ROOT={}", root.display()))
        .arg(format!("--setenv=HOLDER_NAMESPACE_ORACLE={}", oracle.display()))
        .arg(std::env::current_exe().unwrap())
        .args(["--exact", TEST, "--ignored", "--nocapture"]);
    let output = command.output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    eprintln!("{}\n{}", stdout, String::from_utf8_lossy(&output.stderr));
    assert!(output.status.success(),
        "production-profile namespace probe refused or failed: UNKNOWN; qualification must stop");
    assert_eq!(stdout.lines().filter(|line|
        line.starts_with("test result: ok. 1 passed; 0 failed;")).count(), 1,
        "the exact production-profile child test must really execute once");
    assert!(candidate.join("payload").is_file());
    assert!(keeper.0.try_wait().unwrap().is_none());
    assert!(File::open(&jail).unwrap().metadata().unwrap().is_dir());
}

// These selectors re-exec in their own user/mount namespaces. They deliberately
// fail on missing tools, kernel APIs or native backing storage; an unavailable
// qualification environment must not look like a successful native control.
fn isolated_unlinked_test(selector: &str, body: impl FnOnce()) {
    const PHASE: &str = "HOLDER_UNLINKED_NAMESPACE_PARENT";
    let namespace = File::open("/proc/self/ns/mnt").unwrap();
    let current = objects::identity(&namespace).unwrap();
    if let Some(parent) = std::env::var_os(PHASE) {
        assert_ne!(parent.to_str().unwrap(), format!("{}:{}", current.0, current.1));
        body();
        return;
    }
    let output = Command::new("unshare")
        .args(["--user", "--map-root-user", "--mount", "--fork",
            "--kill-child=KILL", "--propagation", "private"])
        .arg(std::env::current_exe().unwrap())
        .args(["--exact", selector, "--ignored", "--nocapture"])
        .env(PHASE, format!("{}:{}", current.0, current.1))
        .output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    eprintln!("{stdout}\n{}", String::from_utf8_lossy(&output.stderr));
    assert!(output.status.success(), "private native namespace control failed");
    assert_eq!(stdout.lines().filter(|line|
        line.starts_with("test result: ok. 1 passed; 0 failed;")).count(), 1,
        "the exact native control must execute once");
}

fn native_deadline() -> Instant { Instant::now() + Duration::from_secs(20) }

fn checked_command(program: &str, arguments: &[&std::ffi::OsStr]) {
    let output = Command::new(program).args(arguments).output().unwrap();
    assert!(output.status.success(), "{program} failed: {}",
        String::from_utf8_lossy(&output.stderr));
}

struct UnlinkedFixture {
    // Drop mounts before removing only this fixture's own directory tree.
    mounted: Vec<PathBuf>,
    owned: OwnedDirectory,
}

impl UnlinkedFixture {
    fn new(tmpfs: bool) -> Self {
        let parent = std::env::var_os("HOLDER_UNLINKED_EXT4_PARENT")
            .map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let root = parent.join(format!("holder-unlinked-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let mut result = Self { mounted: Vec::new(), owned: OwnedDirectory(root) };
        if tmpfs {
            checked_command("mount", &[std::ffi::OsStr::new("-t"),
                std::ffi::OsStr::new("tmpfs"), std::ffi::OsStr::new("tmpfs"),
                result.path().as_os_str()]);
            result.mounted.push(result.path().to_owned());
        }
        let filesystem = super::linux::filesystem_type(&File::open(result.path()).unwrap()).unwrap();
        assert_eq!(filesystem, if tmpfs { 0x0102_1994 } else { 0xef53 },
            "ext4 control requires an actual ext4 parent, not an alternate filesystem");
        for name in ["source", "target", "candidate", "other"] {
            std::fs::create_dir(result.path().join(name)).unwrap();
        }
        result
    }

    fn path(&self) -> &std::path::Path { &self.owned.0 }

    fn bind(&mut self, source: &std::path::Path, target: &std::path::Path) {
        checked_command("mount", &[std::ffi::OsStr::new("--bind"),
            source.as_os_str(), target.as_os_str()]);
        self.mounted.push(target.to_owned());
    }

    fn bind_deleted_directory(&mut self) -> PathBuf {
        let source = self.path().join("source");
        let target = self.path().join("target");
        self.bind(&source, &target);
        std::fs::remove_dir(source).unwrap();
        target
    }
}

impl Drop for UnlinkedFixture {
    fn drop(&mut self) {
        for point in self.mounted.iter().rev() {
            // No lazy detach: successful controls must really release each
            // owned mount, including stacked entries, before directory cleanup.
            let result = Command::new("umount").arg(point).output();
            match result {
                Ok(output) if output.status.success() => (),
                other => {
                    if std::thread::panicking() {
                        eprintln!("native fixture unmount failed: {other:?}");
                    } else {
                        panic!("native fixture unmount failed: {other:?}");
                    }
                }
            }
        }
    }
}

fn directory_root_pass(tmpfs: bool) {
    use std::os::unix::fs::MetadataExt;
    let mut fixture = UnlinkedFixture::new(tmpfs);
    let target = fixture.bind_deleted_directory();
    let task = objects::pin_magic("/proc/self").unwrap();
    let point = File::open(&target).unwrap();
    let metadata = point.metadata().unwrap();
    assert!(metadata.is_dir());
    assert_eq!(metadata.nlink(), 0);
    let identity = objects::identity(&point).unwrap();
    let mount_id = objects::mount_id(&point).unwrap();
    let view = mounts::NativeView::capture(&task, native_deadline()).unwrap();
    let mount = view.mount(mount_id).expect("deleted bind must remain enumerated");
    let proof = view.pin_unlinked_directory_root(mount, native_deadline()).unwrap();
    proof.recheck(native_deadline()).unwrap();
    let candidates = super::owned_kernel_test_support::fixture_set(
        &[fixture.path().join("candidate")]);
    let candidate_view = CandidateView::from_view(view, &candidates.scopes, native_deadline()).unwrap();
    assert!(candidate_view.has_unlinked_directory_root(mount_id));
    let ordinary_id = objects::mount_id(&File::open(fixture.path().join("candidate")).unwrap()).unwrap();
    assert!(!candidate_view.has_unlinked_directory_root(ordinary_id),
        "the proof must exempt only its own root-subtree projection");
    candidate_view.recheck(native_deadline()).unwrap();
    candidate_view.recheck_retained(native_deadline()).unwrap();
    proof.recheck(native_deadline()).unwrap();
    assert_eq!(objects::identity(&point).unwrap(), identity);
    assert_eq!(point.metadata().unwrap().nlink(), 0);
}

#[test]
#[ignore = "requires native ext4 parent, unshare user/mount namespaces and mount tools"]
fn native_unlinked_ext4_directory_root_closes() {
    isolated_unlinked_test(
        "candidates::namespace_fixture::native_unlinked_ext4_directory_root_closes",
        || directory_root_pass(false));
}

#[test]
#[ignore = "requires unshare user/mount namespaces and tmpfs mount tools"]
fn native_unlinked_tmpfs_directory_root_closes() {
    isolated_unlinked_test(
        "candidates::namespace_fixture::native_unlinked_tmpfs_directory_root_closes",
        || directory_root_pass(true));
}

#[test]
#[ignore = "requires unshare user/mount namespaces and tmpfs mount tools"]
fn native_linked_directory_and_file_roots_are_not_exempt() {
    isolated_unlinked_test(
        "candidates::namespace_fixture::native_linked_directory_and_file_roots_are_not_exempt",
        || {
            use std::os::unix::fs::MetadataExt;
            let mut fixture = UnlinkedFixture::new(true);
            let source = fixture.path().join("source");
            let target = fixture.path().join("target");
            fixture.bind(&source, &target);
            let task = objects::pin_magic("/proc/self").unwrap();
            let view = mounts::NativeView::capture(&task, native_deadline()).unwrap();
            let id = objects::mount_id(&File::open(&target).unwrap()).unwrap();
            assert!(File::open(&target).unwrap().metadata().unwrap().nlink() > 0);
            assert!(view.pin_unlinked_directory_root(view.mount(id).unwrap(), native_deadline()).is_err());
            drop(view);
            let source = fixture.path().join("file-source");
            let target = fixture.path().join("file-target");
            std::fs::write(&source, b"real file root").unwrap();
            std::fs::write(&target, b"covered file").unwrap();
            let hardlink = fixture.path().join("candidate/hardlink");
            std::fs::hard_link(&source, &hardlink).unwrap();
            fixture.bind(&source, &target);
            let candidate = super::owned_kernel_test_support::fixture_set(
                &[fixture.path().join("candidate")]);
            for links in [2, 1, 0] {
                if links == 1 { std::fs::remove_file(&source).unwrap(); }
                if links == 0 { std::fs::remove_file(&hardlink).unwrap(); }
                let point = File::open(&target).unwrap();
                assert!(point.metadata().unwrap().is_file());
                assert_eq!(point.metadata().unwrap().nlink(), links);
                let view = mounts::NativeView::capture(&task, native_deadline()).unwrap();
                let id = objects::mount_id(&point).unwrap();
                assert!(view.pin_unlinked_directory_root(view.mount(id).unwrap(), native_deadline()).is_err(),
                    "a regular file is never a directory-root exclusion");
                if links < 2 {
                    assert!(CandidateView::from_view(view, &candidate.scopes, native_deadline()).is_err(),
                        "an unlinked file root must HOLD even with a surviving candidate hardlink");
                }
            }
        });
}

#[test]
#[ignore = "requires unshare user/mount namespaces and tmpfs mount tools"]
fn native_linked_to_unlinked_directory_transition_holds() {
    isolated_unlinked_test(
        "candidates::namespace_fixture::native_linked_to_unlinked_directory_transition_holds",
        || {
            let mut fixture = UnlinkedFixture::new(true);
            let source = fixture.path().join("source");
            let target = fixture.path().join("target");
            fixture.bind(&source, &target);
            let task = objects::pin_magic("/proc/self").unwrap();
            let candidates = super::owned_kernel_test_support::fixture_set(
                &[fixture.path().join("candidate")]);
            let view = mounts::NativeView::capture(&task, native_deadline()).unwrap();
            let retained = CandidateView::from_view(view, &candidates.scopes, native_deadline()).unwrap();
            std::fs::remove_dir(source).unwrap();
            assert!(retained.recheck(native_deadline()).is_err());
            assert!(retained.recheck_retained(native_deadline()).is_err(),
                "closing must not enroll a newly unlinked root");
        });
}

#[test]
#[ignore = "requires unshare user/mount namespaces and tmpfs mount tools"]
fn native_unlinked_root_overmount_identity_and_unique_mount_mismatch_hold() {
    isolated_unlinked_test(
        "candidates::namespace_fixture::native_unlinked_root_overmount_identity_and_unique_mount_mismatch_hold",
        || {
            use std::os::unix::fs::MetadataExt;
            let mut fixture = UnlinkedFixture::new(true);
            let source = fixture.path().join("source");
            let parent_a = fixture.path().join("a");
            let parent_b = fixture.path().join("b");
            let swap = fixture.path().join("swap");
            for parent in [&parent_a, &parent_b] {
                std::fs::create_dir(parent).unwrap();
                std::fs::create_dir(parent.join("target")).unwrap();
            }
            let target = parent_a.join("target");
            let retained_source = parent_b.join("target");
            fixture.bind(&source, &target);
            fixture.bind(&source, &retained_source);
            std::fs::remove_dir(&source).unwrap();
            let task = objects::pin_magic("/proc/self").unwrap();
            let old_point = File::open(&target).unwrap();
            let old_identity = objects::identity(&old_point).unwrap();
            let view = mounts::NativeView::capture(&task, native_deadline()).unwrap();
            let old_record = view.mount(objects::mount_id(&old_point).unwrap()).unwrap();
            view.pin_unlinked_directory_root(old_record, native_deadline()).unwrap()
                .recheck(native_deadline()).unwrap();
            // Moving a live ancestor changes the mountpoint coordinate without
            // attaching or cloning either already-unlinked mount root.
            drop(old_point);
            for (from, to) in [(&parent_a, &swap), (&parent_b, &parent_a), (&swap, &parent_b)] {
                std::fs::rename(from, to).unwrap();
                for point in &mut fixture.mounted {
                    if let Ok(relative) = point.strip_prefix(from) {
                        *point = to.join(relative);
                    }
                }
            }
            let same_inode = File::open(&target).unwrap();
            assert_eq!(objects::identity(&same_inode).unwrap(), old_identity);
            assert_eq!(same_inode.metadata().unwrap().nlink(), 0);
            assert_ne!(objects::unique_mount_identity(&same_inode).unwrap().0,
                old_record.unique_id);
            assert_ne!(objects::mount_id(&same_inode).unwrap(), old_record.id);
            assert!(view.pin_unlinked_directory_root(old_record, native_deadline()).is_err(),
                "the same unlinked inode on a different unique mount must HOLD");
            drop(same_inode);
            checked_command("umount", &[target.as_os_str()]);
            let index = fixture.mounted.iter().rposition(|point| point == &target).unwrap();
            fixture.mounted.remove(index);
            let replacement = fixture.path().join("other");
            fixture.bind(&replacement, &target);
            std::fs::remove_dir(&replacement).unwrap();
            let new_point = File::open(&target).unwrap();
            assert_ne!(objects::identity(&new_point).unwrap(), old_identity);
            assert_ne!(objects::mount_id(&new_point).unwrap(), old_record.id);
            assert!(view.pin_unlinked_directory_root(old_record, native_deadline()).is_err(),
                "a real replacement must not satisfy a stale unique-mount record");
            assert!(view.recheck(native_deadline()).is_err());
        });
}

#[test]
fn unlinked_directory_filesystem_policy_is_pure_not_native_coverage() {
    for (filesystem, kind) in [(0xef53, "ext4"), (0x0102_1994, "tmpfs")] {
        assert!(mounts::unlinked_directory_filesystem(filesystem, kind));
    }
    for (filesystem, kind) in [(0xef53, "ext2"), (0xef53, "ext3"),
        (0x0102_1994, "devtmpfs"), (0xef53, "tmpfs"), (0x0102_1994, "ext4")] {
        assert!(!mounts::unlinked_directory_filesystem(filesystem, kind),
            "shared magic or mismatched mount kind must HOLD: {filesystem:#x}/{kind}");
    }
    for filesystem in [0x5846_5342, 0x8584_58f6, 0x9123_683e, 0x2fc1_2fc1,
        0xe0f5_e1e2, 0x794c_7630, 0x6573_5546, 0, u64::MAX] {
        assert!(!mounts::unlinked_directory_filesystem(filesystem, "ext4")
            && !mounts::unlinked_directory_filesystem(filesystem, "tmpfs"),
            "unsupported filesystem must HOLD: {filesystem:#x}");
    }
}

#[test]
fn unlinked_directory_crypto_classifier_boundary_is_pure_not_native_coverage() {
    const ENCRYPTED: u64 = 0x800;
    // This exercises classifier boundary policy, not a provisioned fscrypt
    // filesystem or a fabricated native statx result.
    assert!(mounts::unlinked_directory_attributes(0xef53, 0, ENCRYPTED));
    assert!(!mounts::unlinked_directory_attributes(0xef53, ENCRYPTED, ENCRYPTED));
    assert!(!mounts::unlinked_directory_attributes(0xef53, 0, 0),
        "ext4 unknown encryption support must HOLD");
    assert!(!mounts::unlinked_directory_attributes(0xef53, ENCRYPTED, 0));
    assert!(mounts::unlinked_directory_attributes(0x0102_1994, 0, 0));
    assert!(mounts::unlinked_directory_attributes(0x0102_1994, 0, ENCRYPTED));
    for mask in [0, ENCRYPTED] {
        assert!(!mounts::unlinked_directory_attributes(0x0102_1994, ENCRYPTED, mask));
    }
    for filesystem in [0, u64::MAX, 0x9123_683e, 0x2fc1_2fc1, 0xe0f5_e1e2] {
        assert!(!mounts::unlinked_directory_attributes(filesystem, 0, ENCRYPTED),
            "unknown or excluded filesystem cannot discharge encryption authority");
    }
}

fn child_bind_hazard_control(unlinked: bool) -> (bool, bool, bool, bool, bool) {
    let mut fixture = UnlinkedFixture::new(true);
    let candidate = fixture.path().join("candidate");
    let inside = candidate.join("inside");
    let child = candidate.join("child");
    let parent_alias = fixture.path().join("parent-alias");
    for path in [&inside, &child, &parent_alias] { std::fs::create_dir(path).unwrap(); }
    let source = fixture.path().join("source");
    fixture.bind(&source, &inside);
    if unlinked { std::fs::remove_dir(&source).unwrap(); }
    let inside_id = objects::mount_id(&File::open(&inside).unwrap()).unwrap();
    // A parent-source alias must still project the candidate subtree. This
    // is a nonrecursive bind, not a second copy of its nested mounts.
    let parent = fixture.path().to_owned();
    fixture.bind(&parent, &parent_alias);
    let mut child_devices = Vec::new();
    for _ in 0..2 {
        checked_command("mount", &[std::ffi::OsStr::new("-t"),
            std::ffi::OsStr::new("tmpfs"), std::ffi::OsStr::new("tmpfs"),
            child.as_os_str()]);
        fixture.mounted.push(child.clone());
        child_devices.push(objects::identity(&File::open(&child).unwrap()).unwrap().0);
    }
    assert_ne!(child_devices[0], child_devices[1], "real stacked superblocks required");
    let candidates = super::owned_kernel_test_support::fixture_set(std::slice::from_ref(&candidate));
    let task = objects::pin_magic("/proc/self").unwrap();
    let native = mounts::NativeView::capture(&task, native_deadline()).unwrap();
    let view = CandidateView::from_view(native, &candidates.scopes, native_deadline()).unwrap();
    assert_eq!(view.has_unlinked_directory_root(inside_id), unlinked);
    let inside_device = objects::identity(&File::open(&inside).unwrap()).unwrap().0;
    let keeps_mountpoint = view.devices.contains(&inside_device);
    let keeps_lower = view.devices.contains(&child_devices[0]);
    let keeps_upper = view.devices.contains(&child_devices[1]);
    let positive = |path: &std::path::Path| {
        let outcome = candidates.matches(&File::open(path).unwrap(), &task,
            super::protocol::ReferenceKind::Fd, native_deadline()).unwrap();
        match outcome {
            super::MatchOutcome::Native(matches) => !matches.is_empty(),
            super::MatchOutcome::NeedsProxy => panic!("ordinary native candidate FD became proxy"),
        }
    };
    let direct_positive = positive(&candidate);
    let parent_positive = positive(&parent_alias.join("candidate"));
    view.recheck(native_deadline()).unwrap();
    view.recheck_retained(native_deadline()).unwrap();
    let result = (keeps_mountpoint, keeps_lower, keeps_upper, direct_positive, parent_positive);
    assert_eq!(result, (true, true, true, true, true),
        "mountpoint, stacked children and parent-source holder proofs must survive");
    result
}

#[test]
#[ignore = "requires unshare user/mount namespaces, tmpfs and stacked bind mount tools"]
fn native_unlinked_child_bind_preserves_linked_parent_mountpoint_and_stacked_hazards() {
    isolated_unlinked_test(
        "candidates::namespace_fixture::native_unlinked_child_bind_preserves_linked_parent_mountpoint_and_stacked_hazards",
        || {
            let linked = child_bind_hazard_control(false);
            let unlinked = child_bind_hazard_control(true);
            assert_eq!(unlinked, linked,
                "opening root exclusion must not change ordinary child-bind behavior");
        });
}
