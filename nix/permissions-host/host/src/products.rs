use crate::HostError;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::process::CommandExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

pub const REQUEST_LIMIT: usize = 16_384;
pub const OUTPUT_LIMIT: usize = 33_554_432;
const TIMEOUT: Duration = Duration::from_secs(115);
pub type Registry = BTreeMap<String, BTreeMap<String, Policy>>;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Policy { pub executable: PathBuf, pub required_grant: String }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Input { pub product_id: String, pub operation_id: String, pub request: String }
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Output { pub response: String, pub exit_code: i32 }
// Product payloads have an explicit output boundary. Audit records never include them.
#[derive(Debug, Serialize)]
pub struct ResultEnvelope { pub output: Output }

pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}
fn immutable_path(path: &Path) -> bool {
    path.starts_with("/nix/store") && path.components().count() >= 5
        && path.components().all(|part| matches!(part, Component::RootDir | Component::Normal(_)))
}
pub fn validate(registry: &Registry) -> Result<(), HostError> {
    for (product, operations) in registry {
        if !valid_id(product) || operations.is_empty() { return Err(HostError::new("policy-denied", "Invalid product operation registry")); }
        for (operation, policy) in operations {
            if !valid_id(operation) || !immutable_path(&policy.executable)
                || !["full-disk-access", "notifications", "screen-recording", "accessibility", "system-audio", "microphone", "automation"].contains(&policy.required_grant.as_str()) {
                return Err(HostError::new("policy-denied", "Invalid fixed product operation policy"));
            }
            let resolved = policy.executable.canonicalize().map_err(|_| HostError::new("policy-denied", "Declared product executable is unavailable"))?;
            let metadata = resolved.metadata().map_err(|_| HostError::new("policy-denied", "Declared product executable is unavailable"))?;
            if !immutable_path(&resolved) || !metadata.is_file() || metadata.permissions().mode() & 0o111 == 0 {
                return Err(HostError::new("policy-denied", "Product executable must resolve to executable code in the Nix store"));
            }
        }
    }
    Ok(())
}
pub fn run(registry: &Registry, grants: &[String], input: &Input, consent_pending: bool, cancelled: &dyn Fn() -> bool) -> Result<ResultEnvelope, HostError> {
    let policy = registry.get(&input.product_id).and_then(|operations| operations.get(&input.operation_id))
        .ok_or_else(|| HostError::new("policy-denied", "Product operation is not declared"))?;
    if !grants.contains(&policy.required_grant) { return Err(HostError::new("policy-denied", "Required grant category disabled")); }
    if consent_pending { return Err(HostError::permission(&policy.required_grant, "Product consent is pending human-present onboarding")); }
    let output = execute(&policy.executable, &input.request, OUTPUT_LIMIT, TIMEOUT, cancelled)?;
    Ok(ResultEnvelope { output })
}

struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        // SAFETY: the child was spawned in its own process group. The owned child
        // remains unreaped until this guard runs, so its PID cannot be reused.
        unsafe { libc::kill(-(self.0.id() as libc::pid_t), libc::SIGKILL); }
        let _ = self.0.wait();
    }
}
fn nonblocking(fd: RawFd) -> Result<(), HostError> {
    // SAFETY: callers retain ownership of the live pipe throughout this call.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(HostError::new("operation-failed", "Cannot bound product pipe I/O"));
    }
    Ok(())
}
fn execute(executable: &Path, request: &str, output_limit: usize, timeout: Duration, cancelled: &dyn Fn() -> bool) -> Result<Output, HostError> {
    if request.len() > REQUEST_LIMIT { return Err(HostError::new("invalid-request", "Product request exceeds byte bound")); }
    if cancelled() { return Err(HostError::new("cancelled", "Product request cancelled")); }
    let deadline = Instant::now() + timeout;
    // No shell, arguments, PATH lookup or caller environment participates.
    let child = Command::new(executable).env_clear().process_group(0)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()
        .map_err(|_| HostError::new("operation-failed", "Cannot start declared product operation"))?;
    let mut child = Process(child);
    let mut stdin = child.0.stdin.take();
    let mut stdout = child.0.stdout.take().ok_or_else(|| HostError::new("operation-failed", "Missing product output pipe"))?;
    nonblocking(stdin.as_ref().ok_or_else(|| HostError::new("operation-failed", "Missing product input pipe"))?.as_raw_fd())?;
    nonblocking(stdout.as_raw_fd())?;
    let mut written = 0;
    let mut output = Vec::new();
    let mut buffer = [0_u8; 16_384];
    loop {
        if cancelled() { return Err(HostError::new("cancelled", "Product request cancelled")); }
        if Instant::now() >= deadline { return Err(HostError::new("deadline-exceeded", "Product operation timed out")); }
        if let Some(pipe) = stdin.as_mut() {
            if written < request.len() {
                match pipe.write(&request.as_bytes()[written..]) {
                    Ok(0) => return Err(HostError::new("operation-failed", "Product input pipe closed")),
                    Ok(count) => written += count,
                    Err(error) if matches!(error.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted) => {},
                    Err(_) => return Err(HostError::new("operation-failed", "Cannot write product request")),
                }
            }
            if written == request.len() { stdin.take(); }
        }
        match stdout.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => {
                if count > output_limit.saturating_sub(output.len()) { return Err(HostError::new("output-limit-exceeded", "Product output exceeds byte bound")); }
                output.extend_from_slice(&buffer[..count]);
                continue;
            }
            Err(error) if matches!(error.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted) => {},
            Err(_) => return Err(HostError::new("operation-failed", "Cannot read product response")),
        }
        let mut descriptors = [
            libc::pollfd { fd: stdout.as_raw_fd(), events: libc::POLLIN, revents: 0 },
            libc::pollfd { fd: stdin.as_ref().map_or(-1, AsRawFd::as_raw_fd), events: libc::POLLOUT, revents: 0 },
        ];
        // SAFETY: both descriptor records and their owned pipes remain live.
        if unsafe { libc::poll(descriptors.as_mut_ptr(), descriptors.len() as libc::nfds_t, 20) } < 0
            && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
            return Err(HostError::new("operation-failed", "Cannot poll product pipes"));
        }
    }
    if written != request.len() { return Err(HostError::new("operation-failed", "Product did not consume complete request")); }
    // Observe exit without reaping, keeping process-group ownership until Drop.
    loop {
        if cancelled() { return Err(HostError::new("cancelled", "Product request cancelled")); }
        if Instant::now() >= deadline { return Err(HostError::new("deadline-exceeded", "Product operation timed out")); }
        let mut status: libc::siginfo_t = unsafe { std::mem::zeroed() };
        // SAFETY: waitid writes one initialized status for our owned child only.
        if unsafe { libc::waitid(libc::P_PID, child.0.id(), &mut status, libc::WEXITED | libc::WNOHANG | libc::WNOWAIT) } != 0 {
            return Err(HostError::new("operation-failed", "Cannot observe product exit"));
        }
        #[cfg(target_os = "macos")]
        let (pid, exit_status) = (status.si_pid, status.si_status);
        #[cfg(not(target_os = "macos"))]
        // SAFETY: waitid initialized these child-status fields.
        let (pid, exit_status) = unsafe { (status.si_pid(), status.si_status()) };
        if pid != 0 {
            if status.si_code != libc::CLD_EXITED { return Err(HostError::new("operation-failed", "Product operation terminated by signal")); }
            let response = String::from_utf8(output).map_err(|_| HostError::new("invalid-product-response", "Product response is not UTF-8"))?;
            return Ok(Output { response, exit_code: exit_status });
        }
        std::thread::park_timeout(Duration::from_millis(5));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture_executable(name: &str) -> PathBuf {
        let path = std::env::split_paths(&std::env::var_os("PATH").expect("Fixture PATH is required"))
            .map(|directory| directory.join(name))
            .find(|path| path.metadata().is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0))
            .unwrap_or_else(|| panic!("Required fixture executable is absent from PATH: {name}"));
        // Multicall binaries dispatch on argv[0], so retain the fixture basename.
        path.parent().expect("Fixture executable needs a parent").canonicalize()
            .expect("Fixture executable parent must resolve").join(name)
    }
    #[test] fn production_bounds_are_fixed() {
        assert_eq!(REQUEST_LIMIT, 16_384);
        assert_eq!(OUTPUT_LIMIT, 32 * 1024 * 1024);
        assert_eq!(TIMEOUT, Duration::from_secs(115));
    }
    #[test] fn production_stdout_limit_is_enforced() {
        assert_eq!(execute(&fixture_executable("yes"), "", OUTPUT_LIMIT, TIMEOUT, &|| false).unwrap_err().code, "output-limit-exceeded");
    }
    #[test] fn undeclared_operations_and_disabled_grants_fail_closed() {
        let mut registry = Registry::new();
        let input = |product: &str, operation: &str| Input { product_id: product.into(), operation_id: operation.into(), request: "private request".into() };
        assert_eq!(run(&registry, &[], &input("reader", "read"), false, &|| false).unwrap_err().code, "policy-denied");
        registry.insert("reader".into(), BTreeMap::from([("read".into(), Policy { executable: "/nix/store/absent/bin/reader".into(), required_grant: "full-disk-access".into() })]));
        assert_eq!(run(&registry, &[], &input("reader", "unknown"), false, &|| false).unwrap_err().code, "policy-denied");
        assert_eq!(run(&registry, &[], &input("reader", "read"), false, &|| false).unwrap_err().code, "policy-denied");
        assert_eq!(run(&registry, &["full-disk-access".into()], &input("reader", "read"), true, &|| false).unwrap_err().code, "permission-required");
    }
    #[test] fn immutable_policy_paths_reject_escape_and_mutable_code() {
        for path in ["/bin/cat", "/nix/store/pkg/../bin/cat", "/nix/store/pkg"] { assert!(!immutable_path(Path::new(path))); }
        assert!(immutable_path(Path::new("/nix/store/hash-reader/bin/reader")));
    }
    #[test] fn exact_utf8_round_trip_and_request_bound() {
        let request = " {\"text\":\"é\\n\"}\n\0";
        let output = execute(&fixture_executable("cat"), request, OUTPUT_LIMIT, Duration::from_secs(2), &|| false).unwrap();
        assert_eq!(output.response, request);
        assert_eq!(output.exit_code, 0);
        assert_eq!(execute(&fixture_executable("cat"), &"x".repeat(REQUEST_LIMIT + 1), OUTPUT_LIMIT, TIMEOUT, &|| false).unwrap_err().code, "invalid-request");
        assert_eq!(execute(&fixture_executable("cat"), &"x".repeat(REQUEST_LIMIT), OUTPUT_LIMIT, Duration::from_secs(2), &|| false).unwrap().response.len(), REQUEST_LIMIT);
    }
    #[test] fn stdout_limit_and_deadline_are_enforced() {
        assert_eq!(execute(&fixture_executable("cat"), "12345", 4, Duration::from_secs(2), &|| false).unwrap_err().code, "output-limit-exceeded");
        assert_eq!(execute(&fixture_executable("cat"), "", OUTPUT_LIMIT, Duration::ZERO, &|| false).unwrap_err().code, "deadline-exceeded");
        assert_eq!(execute(&fixture_executable("yes"), "", usize::MAX, Duration::from_millis(1), &|| false).unwrap_err().code, "deadline-exceeded");
    }
    #[test] fn cancellation_stops_active_child() {
        let polls = std::cell::Cell::new(0);
        assert_eq!(execute(&fixture_executable("yes"), "", OUTPUT_LIMIT, TIMEOUT, &|| { polls.set(polls.get() + 1); polls.get() > 2 }).unwrap_err().code, "cancelled");
    }
    #[test] fn process_guard_kills_group_and_reaps_child() {
        let child = Command::new(fixture_executable("yes")).process_group(0).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        let pid = child.id() as libc::pid_t;
        drop(Process(child));
        // SAFETY: signal zero observes group existence and waitpid probes only
        // the already-reaped fixture child.
        assert_eq!(unsafe { libc::kill(-pid, 0) }, -1);
        assert_eq!(unsafe { libc::waitpid(pid, std::ptr::null_mut(), libc::WNOHANG) }, -1);
        assert_eq!(std::io::Error::last_os_error().raw_os_error(), Some(libc::ECHILD));
    }
    #[test] fn normal_nonzero_exits_preserve_stdout() {
        let output = execute(&fixture_executable("false"), "", OUTPUT_LIMIT, Duration::from_secs(2), &|| false).unwrap();
        assert_eq!(output.response, "");
        assert_eq!(output.exit_code, 1);
        struct Fixture(PathBuf);
        impl Drop for Fixture { fn drop(&mut self) { let _ = std::fs::remove_file(&self.0); } }
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let fixture = Fixture(std::env::temp_dir().join(format!("product-exit-fixture-{}-{nonce}", std::process::id())));
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&fixture.0).unwrap();
        let shell = fixture_executable("sh");
        writeln!(file, "#!{}\nprintf '{{\"ok\":false}}\\n'\nexit 2", shell.display()).unwrap();
        file.set_permissions(std::fs::Permissions::from_mode(0o700)).unwrap();
        drop(file);
        let output = execute(&fixture.0, "", OUTPUT_LIMIT, Duration::from_secs(2), &|| false).unwrap();
        assert_eq!(output.response, "{\"ok\":false}\n");
        assert_eq!(output.exit_code, 2);
    }
}
