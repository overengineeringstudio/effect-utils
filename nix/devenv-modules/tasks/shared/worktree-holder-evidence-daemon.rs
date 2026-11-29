//! Fixed read-only Docker transport authenticated through systemd's actual listener.
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};
use super::{client, decode, linux, listener, objects};

const SOCKET: &str = "/run/docker.sock";
const MAX_RESPONSE: usize = 8 * 1024 * 1024;
const MAX_HEADER: usize = 32 * 1024;
fn invalid(message: &'static str) -> io::Error { io::Error::other(message) }
fn due(deadline: Instant) -> io::Result<()> {
    if Instant::now() >= deadline { Err(invalid("daemon evidence deadline")) } else { Ok(()) }
}

fn unit(name: &'static str, deadline: Instant) -> io::Result<BTreeMap<String, String>> {
    let properties = match name {
        "docker.socket" => "ActiveState,SubState,InvocationID,Triggers,SocketUser,SocketGroup,SocketMode,Listen",
        "docker.service" => "ActiveState,SubState,InvocationID,MainPID,ControlGroup,ExecStart",
        _ => return Err(invalid("unadmitted systemd unit")),
    };
    let bytes = decode::metadata(env!("HOLDER_EVIDENCE_SYSTEMCTL"),
        &["--no-pager", "show", "--property", properties, "--", name], deadline)?;
    let text = std::str::from_utf8(&bytes).map_err(|_| invalid("non-text unit metadata"))?;
    let mut values = BTreeMap::new();
    for line in text.lines() {
        let (key, value) = line.split_once('=').ok_or_else(|| invalid("malformed unit metadata"))?;
        if let Some(previous) = values.get(key) {
            if key != "Listen" || previous != value { return Err(invalid("duplicate or distinct unit metadata")); }
        } else {
            values.insert(key.to_owned(), value.to_owned());
        }
    }
    if values.get("ActiveState").map(String::as_str) != Some("active")
        || !values.get("InvocationID").is_some_and(|id| id.len() == 32 && id.bytes().all(|c| c.is_ascii_hexdigit())) {
        return Err(invalid("inactive or unbound systemd unit"));
    }
    Ok(values)
}

struct HeldProcess {
    process: client::Process,
    pidfd: OwnedFd,
    namespaces: Vec<File>,
    executable: File,
    cgroup: String,
}
impl HeldProcess {
    fn pin(pid: u32) -> io::Result<Self> {
        let process = client::process(pid)?;
        let pidfd = linux::pin_process(pid)?;
        if client::uids(pid)? != [0; 4] { return Err(invalid("non-root activation process")); }
        let mut namespaces = Vec::new();
        for name in ["user", "pid", "mnt", "net"] {
            let actual = objects::pin_magic(format!("/proc/{pid}/ns/{name}"))?;
            let initial = objects::pin_magic(format!("/proc/1/ns/{name}"))?;
            if objects::identity(&actual)? != objects::identity(&initial)? { return Err(invalid("daemon outside initial namespaces")); }
            namespaces.push(actual);
        }
        let executable = objects::pin_magic(format!("/proc/{pid}/exe"))?;
        let cgroup = objects::bounded_text(format!("/proc/{pid}/cgroup"), 65536)?;
        let held = Self { process, pidfd, namespaces, executable, cgroup };
        held.recheck()?;
        Ok(held)
    }
    fn recheck(&self) -> io::Result<()> {
        let pid = self.process.pid;
        if !client::process(pid)?.same_identity(&self.process) || client::uids(pid)? != [0; 4]
            || objects::identity(&objects::pin_magic(format!("/proc/{pid}/exe"))?)? != objects::identity(&self.executable)?
            || objects::bounded_text(format!("/proc/{pid}/cgroup"), 65536)? != self.cgroup {
            return Err(invalid("activation process changed"));
        }
        for (name, held) in ["user", "pid", "mnt", "net"].iter().zip(&self.namespaces) {
            if objects::identity(&objects::pin_magic(format!("/proc/{pid}/ns/{name}"))?)? != objects::identity(held)? {
                return Err(invalid("activation namespace changed"));
            }
        }
        Ok(())
    }
    fn inspect_fd(&self, number: i32) -> io::Result<File> {
        self.recheck()?;
        let descriptor = File::from(linux::inspect_process_fd(&self.pidfd, number)?);
        self.recheck()?;
        Ok(descriptor)
    }
}

pub struct Activation {
    socket_unit: BTreeMap<String, String>,
    daemon_unit: BTreeMap<String, String>,
    systemd: HeldProcess,
    daemon: HeldProcess,
    executables: ExecutablePair,
    path: File,
    listeners: Vec<ActivationListener>,
}
struct ActivationListener {
    daemon_number: i32,
    manager_number: i32,
    daemon_socket: File,
    manager_socket: File,
    bound: listener::Listener,
}

// The immutable launcher may exec a different immutable ELF (Nix's binary
// wrapper). Neither systemd metadata nor /proc alone can enroll that pair.
struct ExecutablePair {
    launcher_path: &'static str,
    executable_path: &'static str,
    launcher: File,
    executable: File,
}
fn store_executable_path(path: &str) -> bool {
    path.strip_prefix("/nix/store/").is_some_and(|relative| {
        relative.split('/').count() >= 2
            && relative.split('/').all(|part| !part.is_empty() && part != "." && part != "..")
            && !path.contains(|c: char| c.is_whitespace() || c == '\0')
    })
}
fn immutable_executable(path: &str) -> io::Result<File> {
    if !store_executable_path(path) || !store_executable_path(
        fs::canonicalize(path)?.to_str().ok_or_else(|| invalid("non-text daemon executable"))?
    ) { return Err(invalid("daemon executable outside immutable store")); }
    let file = objects::pin_magic(path)?;
    let stat = file.metadata()?;
    if !stat.is_file() || stat.uid() != 0 || stat.mode() & 0o022 != 0
        || stat.mode() & 0o111 == 0 || !objects::native_filesystem(&file)? {
        return Err(invalid("unsafe daemon executable"));
    }
    Ok(file)
}
impl ExecutablePair {
    fn pin(exec_start: &str, launcher_path: &'static str, executable_path: &'static str, live: &File) -> io::Result<Self> {
        let mut paths = exec_start.split("path=");
        paths.next();
        let path = paths.next().and_then(|v| v.split(" ;").next())
            .ok_or_else(|| invalid("missing daemon executable metadata"))?;
        if path != launcher_path || paths.next().is_some() {
            return Err(invalid("daemon launcher policy mismatch"));
        }
        let pair = Self {
            launcher_path, executable_path,
            launcher: immutable_executable(launcher_path)?,
            executable: immutable_executable(executable_path)?,
        };
        pair.recheck(live)?;
        Ok(pair)
    }
    fn recheck(&self, live: &File) -> io::Result<()> {
        for (path, held) in [(self.launcher_path, &self.launcher), (self.executable_path, &self.executable)] {
            let current = immutable_executable(path)?;
            if objects::identity(&current)? != objects::identity(held)?
                || objects::mount_id(&current)? != objects::mount_id(held)? {
                return Err(invalid("daemon executable policy generation changed"));
            }
        }
        if objects::identity(&self.executable)? != objects::identity(live)?
            || objects::mount_id(&self.executable)? != objects::mount_id(live)? {
            return Err(invalid("daemon executable identity mismatch"));
        }
        Ok(())
    }
}
fn socket_path() -> io::Result<File> {
    // Unlike /var/run, this fixed initial-host path needs no symlinks.
    let root = objects::pin_magic("/")?;
    let path = objects::pin_beneath(&root, std::ffi::OsStr::new("run/docker.sock"))?;
    let stat = path.metadata()?;
    if !stat.file_type().is_socket() || stat.uid() != 0 || stat.mode() & 0o7777 != 0o660 {
        return Err(invalid("unsafe Docker socket path"));
    }
    Ok(path)
}
type FixedListener = (i32, File, listener::Listener);
struct ListenerSlot {
    target: std::path::PathBuf,
    socket: Option<File>,
    bound: Option<listener::Listener>,
}
fn fixed_listeners(process: &HeldProcess, deadline: Instant) -> io::Result<Vec<FixedListener>> {
    fixed_listeners_bracket(process, deadline, |_| Ok(()))
}
fn fixed_listeners_bracket(
    process: &HeldProcess, deadline: Instant,
    mut after_enumeration: impl FnMut(usize) -> io::Result<()>,
) -> io::Result<Vec<FixedListener>> {
    // One opening and one closing census, never an unbounded retry. Missing
    // opening slots authorize nothing: only their closing absence can discharge
    // them. Keep every socket OFD, not just positives, to detect socket reuse.
    process.recheck()?;
    let mut scans = [None, None];
    for pass in 0..2 {
        let numbers = descriptor_numbers(process.process.pid, deadline)?;
        after_enumeration(pass)?;
        let mut slots = BTreeMap::new();
        for &number in &numbers {
            due(deadline)?;
            let target = match fs::read_link(format!("/proc/{}/fd/{number}", process.process.pid)) {
                Ok(target) => target,
                Err(error) if pass == 0 && error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            // Text is only a candidate filter. Actual socket identity remains
            // pidfd_getfd plus helper-local KCMP, and binding is SIOCUNIXFILE.
            let socket = if target.as_os_str().as_encoded_bytes().starts_with(b"socket:[") {
                match process.inspect_fd(number) {
                    Ok(socket) => Some(socket),
                    Err(error) if pass == 0 && error.raw_os_error() == Some(9) => continue,
                    Err(error) => return Err(error),
                }
            } else { None };
            let bound = socket.as_ref().map(listener::query).transpose()?.flatten();
            slots.insert(number, ListenerSlot { target, socket, bound });
        }
        process.recheck()?;
        scans[pass] = Some((numbers, slots));
    }
    let (opening_numbers, opening) = scans[0].take().expect("opening census");
    let (closing_numbers, closing) = scans[1].take().expect("closing census");
    // A missing opening read must still be absent. New numbers, including
    // aliases of a retained listener, are churn rather than negative evidence.
    for number in &closing_numbers {
        if opening_numbers.binary_search(number).is_err() || !opening.contains_key(number) {
            return Err(invalid("activation descriptor appeared during closing"));
        }
    }
    let mut result = Vec::new();
    for (number, before) in opening {
        let Some(after) = closing.get(&number) else {
            if before.bound.is_some() { return Err(invalid("activation listener disappeared")); }
            continue;
        };
        if before.target != after.target || before.bound.is_some() != after.bound.is_some() {
            return Err(invalid("activation descriptor changed during closing"));
        }
        match (&before.socket, &after.socket) {
            (Some(left), Some(right)) if linux::same_open_file(left, right)? => (),
            (None, None) => (),
            _ => return Err(invalid("activation socket OFD changed during closing")),
        }
        if let (Some(socket), Some(bound)) = (before.socket, before.bound) {
            if result.len() >= 256 { return Err(invalid("fixed listener bound")); }
            bound.recheck(&socket)?;
            result.push((number, socket, bound));
        }
    }
    // No third attempt: continuing churn, generation changes, and listeners
    // added after the closing reads all fail closed. Retained positives survive
    // until their original slots have been natively checked again.
    if descriptor_numbers(process.process.pid, deadline)? != closing_numbers {
        return Err(invalid("activation descriptor census did not close"));
    }
    for (number, slot) in &closing {
        due(deadline)?;
        if fs::read_link(format!("/proc/{}/fd/{number}", process.process.pid))? != slot.target {
            return Err(invalid("activation closing slot changed"));
        }
        if let Some(socket) = &slot.socket {
            let actual = process.inspect_fd(*number)?;
            if !linux::same_open_file(socket, &actual)?
                || listener::query(&actual)?.is_some() != slot.bound.is_some() {
                return Err(invalid("activation closing socket changed"));
            }
            if let Some(bound) = &slot.bound { bound.recheck(&actual)?; }
        }
    }
    process.recheck()?;
    Ok(result)
}
fn descriptor_numbers(pid: u32, deadline: Instant) -> io::Result<Vec<i32>> {
    let mut numbers = Vec::new();
    for entry in fs::read_dir(format!("/proc/{pid}/fd"))? {
        due(deadline)?;
        if numbers.len() >= 65536 { return Err(invalid("activation FD census bound")); }
        let name = entry?.file_name();
        let number = name.to_str().and_then(|n| n.parse::<i32>().ok()).filter(|n| *n >= 0)
            .ok_or_else(|| invalid("invalid activation FD entry"))?;
        numbers.push(number);
    }
    numbers.sort_unstable();
    Ok(numbers)
}
impl Activation {
    pub fn attest(deadline: Instant) -> io::Result<Self> {
        due(deadline)?;
        linux::initial_namespace_ids()?;
        if !linux::is_real_root() { return Err(invalid("activation proof requires real root")); }
        let socket_unit = unit("docker.socket", deadline)?;
        if socket_unit.get("Triggers").map(String::as_str) != Some("docker.service")
            || socket_unit.get("SocketUser").map(String::as_str) != Some("root")
            || socket_unit.get("SocketGroup").map(String::as_str) != Some("docker")
            || socket_unit.get("SocketMode").map(String::as_str) != Some("0660")
            || !socket_unit.get("Listen").is_some_and(|v| !v.is_empty() && v.split(" (Stream)").filter(|s| !s.trim().is_empty()).all(|s| s.trim() == SOCKET) && v.ends_with(" (Stream)")) {
            return Err(invalid("unsupported Docker activation configuration"));
        }
        let daemon_unit = unit("docker.service", deadline)?;
        let pid = daemon_unit.get("MainPID").and_then(|v| v.parse::<u32>().ok()).filter(|p| *p > 1)
            .ok_or_else(|| invalid("missing daemon main process"))?;
        let systemd = HeldProcess::pin(1)?;
        let daemon = HeldProcess::pin(pid)?;
        if daemon.cgroup.trim() != "0::/system.slice/docker.service"
            || daemon_unit.get("ControlGroup").map(String::as_str) != Some("/system.slice/docker.service") {
            return Err(invalid("daemon cgroup mismatch"));
        }
        // ExecStart is checked against the declared launcher; the kernel exe
        // is checked independently against the declared post-wrapper ELF.
        let exec = daemon_unit.get("ExecStart").ok_or_else(|| invalid("missing daemon executable metadata"))?;
        let executables = ExecutablePair::pin(exec,
            env!("HOLDER_EVIDENCE_DAEMON_LAUNCHER"),
            env!("HOLDER_EVIDENCE_DAEMON_EXECUTABLE"), &daemon.executable)?;
        let path = socket_path()?;
        let managers = fixed_listeners(&systemd, deadline)?;
        let mut listeners = Vec::new();
        for (number, socket, bound) in fixed_listeners(&daemon, deadline)? {
            let mut same = None;
            for (manager_number, manager_socket, _) in &managers {
                due(deadline)?;
                if linux::same_open_file(&socket, manager_socket)? {
                    bound.recheck(manager_socket)?;
                    same = Some((*manager_number, manager_socket.try_clone()?));
                    break;
                }
            }
            let (manager_number, manager_socket) = same.ok_or_else(|| invalid("fixed listener not shared by PID1 and dockerd"))?;
            listeners.push(ActivationListener { daemon_number: number, manager_number, daemon_socket: socket, manager_socket, bound });
        }
        // Trusted systemd/Docker normal descriptor delegation is a premise,
        // not an exhaustive host-wide sole-holder claim. Every discovered
        // fixed activation object must nevertheless be shared by both peers.
        for (_, manager_socket, _) in &managers {
            let mut shared = false;
            for held in &listeners {
                if linux::same_open_file(manager_socket, &held.daemon_socket)? { shared = true; break; }
            }
            if !shared { return Err(invalid("unexpected fixed activation delegation")); }
        }
        let mut current = 0;
        for (index, held) in listeners.iter().enumerate() {
            if held.bound.matches_path(&path)? {
                let mut alias = false;
                for previous in &listeners[..index] {
                    if linux::same_open_file(&held.daemon_socket, &previous.daemon_socket)? { alias = true; break; }
                }
                if !alias { current += 1; }
            }
        }
        if current != 1 { return Err(invalid("ambiguous or absent current Docker listener")); }
        let proof = Self { socket_unit, daemon_unit, systemd, daemon, executables, path, listeners };
        proof.recheck(deadline)?;
        Ok(proof)
    }
    pub fn recheck(&self, deadline: Instant) -> io::Result<()> {
        due(deadline)?;
        self.systemd.recheck()?;
        self.daemon.recheck()?;
        self.executables.recheck(&self.daemon.executable)?;
        let path = socket_path()?;
        if unit("docker.socket", deadline)? != self.socket_unit || unit("docker.service", deadline)? != self.daemon_unit
            || objects::identity(&path)? != objects::identity(&self.path)?
            || objects::mount_id(&path)? != objects::mount_id(&self.path)? {
            return Err(invalid("Docker activation generation changed"));
        }
        for held in &self.listeners {
            due(deadline)?;
            if !linux::same_open_file(&held.daemon_socket, &held.manager_socket)? {
                return Err(invalid("held activation OFDs differ"));
            }
            held.bound.recheck(&held.daemon_socket)?;
            held.bound.recheck(&held.manager_socket)?;
            for (process, number, socket) in [
                (&self.daemon, held.daemon_number, &held.daemon_socket),
                (&self.systemd, held.manager_number, &held.manager_socket),
            ] {
                let actual = process.inspect_fd(number)?;
                if !linux::same_open_file(&actual, socket)? {
                    return Err(invalid("Docker activation listener descriptor changed"));
                }
                held.bound.recheck(&actual)?;
            }
        }
        for process in [&self.daemon, &self.systemd] {
            for (_, socket, _) in fixed_listeners(process, deadline)? {
                let mut known = false;
                for held in &self.listeners {
                    if linux::same_open_file(&socket, &held.daemon_socket)? { known = true; break; }
                }
                if !known { return Err(invalid("unexpected new fixed activation object")); }
            }
        }
        Ok(())
    }
}

pub enum Resource { Container, Image }
pub struct Response { pub body: Vec<u8>, stream: UnixStream }
impl Response {
    pub fn recheck(&self, activation: &Activation, deadline: Instant) -> io::Result<()> {
        due(deadline)?;
        let peer = linux::socket_peer(&self.stream)?;
        if peer.pid != 1 || peer.uid != 0 || peer.gid != 0 { return Err(invalid("activated connection peer changed")); }
        activation.recheck(deadline)
    }
}
pub fn get(activation: &Activation, resource: Resource, deadline: Instant) -> io::Result<Response> {
    activation.recheck(deadline)?;
    let mut stream = linux::connect_unix(SOCKET, deadline)?;
    let peer = linux::socket_peer(&stream)?;
    if peer.pid != 1 || peer.uid != 0 || peer.gid != 0 { return Err(invalid("unattested activated Docker peer")); }
    activation.recheck(deadline)?;
    validate_policy()?;
    let resource = match resource {
        Resource::Container => format!("/containers/{}/json", env!("HOLDER_EVIDENCE_MANAGED_CONTAINER")),
        Resource::Image => format!("/images/{}/json", env!("HOLDER_EVIDENCE_MANAGED_IMAGE")),
    };
    stream.set_write_timeout(Some(deadline.saturating_duration_since(Instant::now()).min(Duration::from_secs(2))))?;
    let request = format!("GET {resource} HTTP/1.0\r\nHost: localhost\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes())?;
    let mut bytes = Vec::with_capacity(16384);
    let mut buffer = [0; 16384];
    loop {
        due(deadline)?;
        stream.set_read_timeout(Some(deadline.saturating_duration_since(Instant::now()).min(Duration::from_secs(2))))?;
        let count = stream.read(&mut buffer)?;
        if count == 0 { break; }
        if bytes.len() + count > MAX_RESPONSE + MAX_HEADER { return Err(invalid("oversized daemon response")); }
        bytes.extend_from_slice(&buffer[..count]);
    }
    let response = Response { body: decode_response(bytes)?, stream };
    response.recheck(activation, deadline)?;
    Ok(response)
}
fn decode_response(mut bytes: Vec<u8>) -> io::Result<Vec<u8>> {
    let end = bytes.windows(4).position(|b| b == b"\r\n\r\n").ok_or_else(|| invalid("incomplete daemon header"))?;
    if end > MAX_HEADER { return Err(invalid("oversized daemon header")); }
    let header = std::str::from_utf8(&bytes[..end]).map_err(|_| invalid("non-text daemon header"))?;
    let mut lines = header.split("\r\n");
    if !matches!(lines.next(), Some("HTTP/1.0 200 OK" | "HTTP/1.1 200 OK")) { return Err(invalid("daemon response not successful")); }
    let mut length = None;
    let mut content_type = false;
    for line in lines {
        let (name, value) = line.split_once(':').ok_or_else(|| invalid("malformed daemon header"))?;
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') { return Err(invalid("invalid daemon header name")); }
        let value = value.trim();
        if name.eq_ignore_ascii_case("content-length") {
            if length.is_some() || value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) { return Err(invalid("ambiguous daemon length")); }
            length = Some(value.parse::<usize>().map_err(|_| invalid("daemon length overflow"))?);
        } else if name.eq_ignore_ascii_case("transfer-encoding") || (name.eq_ignore_ascii_case("content-encoding") && value != "identity") {
            return Err(invalid("encoded daemon response"));
        } else if name.eq_ignore_ascii_case("content-type") {
            if content_type || value.split(';').next().map(str::trim) != Some("application/json") { return Err(invalid("non-JSON daemon response")); }
            content_type = true;
        }
    }
    let actual = bytes.len() - end - 4;
    if !content_type || actual == 0 || actual > MAX_RESPONSE || length.is_some_and(|n| n != actual) { return Err(invalid("incomplete daemon body")); }
    bytes.drain(..end + 4);
    Ok(bytes)
}

pub(super) fn validate_policy() -> io::Result<()> {
    if !identifier(env!("HOLDER_EVIDENCE_MANAGED_CONTAINER"), false)
        || !identifier(env!("HOLDER_EVIDENCE_MANAGED_IMAGE"), true)
    { return Err(invalid("invalid compiled managed Docker identifier")); }
    if !store_executable_path(env!("HOLDER_EVIDENCE_DAEMON_LAUNCHER"))
        || !store_executable_path(env!("HOLDER_EVIDENCE_DAEMON_EXECUTABLE")) {
        return Err(invalid("invalid compiled daemon executable pair"));
    }
    Ok(())
}

fn identifier(value: &str, image: bool) -> bool {
    !value.is_empty() && value.len() <= 255
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value.bytes().all(|byte| byte.is_ascii_alphanumeric()
            || matches!(byte, b'_' | b'-' | b'.')
            || (image && matches!(byte, b'/' | b':' | b'@')))
        && !value.split('/').any(|part| part.is_empty() || part == "." || part == "..")
}

#[cfg(test)]
mod tests {
    use super::{decode_response, identifier};

    // Hooks schedule real mutations in an owned native child; no descriptor,
    // process, or listener evidence is mocked.
    static ACTIVATION_FD_FIXTURE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    struct OwnedChild {
        child: std::process::Child,
        input: std::process::ChildStdin,
        output: std::io::BufReader<std::process::ChildStdout>,
    }
    impl OwnedChild {
        fn spawn() -> Self {
            use std::process::{Command, Stdio};
            let module = module_path!().split_once("::").unwrap().1;
            let mut child = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", &format!("{module}::activation_fd_native_child"), "--ignored", "--nocapture"])
                .env("HOLDER_ACTIVATION_FD_CHILD", "1")
                .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit())
                .spawn().unwrap();
            let input = child.stdin.take().unwrap();
            let output = std::io::BufReader::new(child.stdout.take().unwrap());
            let mut owned = Self { child, input, output };
            owned.marker("READY");
            owned
        }
        fn marker(&mut self, expected: &str) {
            use std::io::BufRead;
            loop {
                let mut line = String::new();
                assert_ne!(self.output.read_line(&mut line).unwrap(), 0, "native child exited before {expected}");
                if line.trim() == expected { return; }
            }
        }
        fn change(&mut self, command: u8) -> std::io::Result<()> {
            use std::io::Write;
            self.input.write_all(&[command])?;
            self.input.flush()?;
            if command == b'X' { self.child.wait()?; } else { self.marker("ACK"); }
            Ok(())
        }
    }
    impl Drop for OwnedChild {
        fn drop(&mut self) { let _ = self.child.kill(); let _ = self.child.wait(); }
    }

    #[test]
    #[ignore = "child entrypoint for isolated native activation FD controls"]
    fn activation_fd_native_child() {
        use std::io::{Read, Write};
        use std::os::fd::AsRawFd;
        use std::os::unix::net::{UnixListener, UnixStream};
        if std::env::var_os("HOLDER_ACTIVATION_FD_CHILD").is_none() { return; }
        let mut unrelated = Some(std::fs::File::open("/dev/null").unwrap());
        let number = unrelated.as_ref().unwrap().as_raw_fd();
        // Bind must create this path: never remove an existing daemon socket.
        // Unlink only our new path; SIOCUNIXFILE retains the native bound object.
        let mut listener = Some(UnixListener::bind(super::SOCKET).unwrap());
        std::fs::remove_file(super::SOCKET).unwrap();
        let mut duplicates = Vec::new();
        let mut sockets = Vec::new();
        println!("\nREADY");
        std::io::stdout().flush().unwrap();
        loop {
            let mut command = [0];
            if std::io::stdin().read_exact(&mut command).is_err() { return; }
            match command[0] {
                b'C' => { unrelated.take(); }
                b'R' => {
                    unrelated.take();
                    let duplicate = listener.as_ref().unwrap().try_clone().unwrap();
                    assert_eq!(duplicate.as_raw_fd(), number, "real lowest-free-slot reuse");
                    duplicates.push(duplicate);
                }
                b'D' => {
                    duplicates.push(listener.as_ref().unwrap().try_clone().unwrap());
                    listener.take();
                }
                b'N' => { sockets.push(UnixStream::pair().unwrap()); }
                b'X' => return,
                _ => panic!("unadmitted native child command"),
            }
            println!("\nACK");
            std::io::stdout().flush().unwrap();
        }
    }

    fn activation_fd_control(command: u8, pass: usize) -> std::io::Result<Vec<super::FixedListener>> {
        let mut child = OwnedChild::spawn();
        let process = super::HeldProcess::pin(child.child.id()).unwrap();
        super::fixed_listeners_bracket(&process,
            std::time::Instant::now() + std::time::Duration::from_secs(10),
            |at| if at == pass { child.change(command) } else { Ok(()) })
    }

    fn activation_fd_unknown(command: u8) {
        let error = activation_fd_control(command, 1).err().expect("native churn must veto activation");
        let request = super::super::Request {
            version: 2, nonce: "0123456789abcdef0123456789abcdef".into(),
            kind: super::super::Kind::Worktree,
            paths: vec!["/var/lib/holder-fixture/worktree".into()], store: None,
        };
        let observation = super::super::unknown(&request, &error);
        assert!(!observation.complete);
        let root = &observation.roots[0];
        assert_eq!(root.status, super::super::Status::Unknown);
        assert!(!root.complete && !root.references_complete);
    }

    #[test]
    #[ignore = "requires isolated Linux root with native pidfd_getfd, kcmp and SIOCUNIXFILE"]
    fn activation_unrelated_fd_disappearance_closes_with_retained_listener() {
        let _guard = ACTIVATION_FD_FIXTURE.lock().unwrap();
        let listeners = activation_fd_control(b'C', 0).unwrap();
        assert_eq!(listeners.len(), 1);
        listeners[0].2.recheck(&listeners[0].1).unwrap();
    }

    #[test]
    #[ignore = "requires isolated Linux root with native pidfd_getfd, kcmp and SIOCUNIXFILE"]
    fn activation_reused_opening_slot_retains_listener_positive() {
        let _guard = ACTIVATION_FD_FIXTURE.lock().unwrap();
        let listeners = activation_fd_control(b'R', 0).unwrap();
        assert_eq!(listeners.len(), 2);
        assert!(super::linux::same_open_file(&listeners[0].1, &listeners[1].1).unwrap());
    }

    #[test]
    #[ignore = "requires isolated Linux root with native pidfd_getfd, kcmp and SIOCUNIXFILE"]
    fn activation_closing_slot_reuse_cannot_hide_listener() {
        let _guard = ACTIVATION_FD_FIXTURE.lock().unwrap();
        activation_fd_unknown(b'R');
    }

    #[test]
    #[ignore = "requires isolated Linux root with native pidfd_getfd, kcmp and SIOCUNIXFILE"]
    fn activation_listener_dup_to_new_slot_while_original_closes_vetoes() {
        let _guard = ACTIVATION_FD_FIXTURE.lock().unwrap();
        activation_fd_unknown(b'D');
    }

    #[test]
    #[ignore = "requires isolated Linux root with native pidfd_getfd, kcmp and SIOCUNIXFILE"]
    fn activation_new_socket_and_persistent_closing_churn_are_unknown() {
        let _guard = ACTIVATION_FD_FIXTURE.lock().unwrap();
        activation_fd_unknown(b'N');
        activation_fd_unknown(b'C');
    }

    #[test]
    #[ignore = "requires isolated Linux root with native pidfd_getfd, kcmp and SIOCUNIXFILE"]
    fn activation_process_generation_cannot_hide_behind_closing_absence() {
        let _guard = ACTIVATION_FD_FIXTURE.lock().unwrap();
        activation_fd_unknown(b'X');
    }

    #[test]
    #[ignore = "requires isolated Linux root with native pidfd_getfd and kcmp privileges"]
    fn standard_socket_inspection_is_not_request_or_listener_admission() {
        use std::io::Read;
        use std::os::fd::{AsRawFd, OwnedFd};
        use std::os::unix::fs::FileTypeExt;
        use std::os::unix::net::UnixStream;
        use std::process::{Command, Stdio};
        use std::time::{Duration, Instant};
        use super::{HeldProcess, fixed_listeners, linux, listener};

        struct Child(std::process::Child);
        impl Drop for Child {
            fn drop(&mut self) { let _ = self.0.kill(); let _ = self.0.wait(); }
        }
        let (mut reader, socket) = UnixStream::pair().unwrap();
        reader.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        // The real fixture exec writes R on stdout and waits. All three child
        // standard streams are this socket; the test runner's streams stay intact.
        let child = Child(Command::new(concat!(
            env!("HOLDER_EVIDENCE_DAEMON_PAIR_FIXTURE"), "/bin/dockerd"))
            .stdin(Stdio::from(OwnedFd::from(socket.try_clone().unwrap())))
            .stdout(Stdio::from(OwnedFd::from(socket.try_clone().unwrap())))
            .stderr(Stdio::from(OwnedFd::from(socket.try_clone().unwrap())))
            .spawn().unwrap());
        let mut ready = [0; 1];
        reader.read_exact(&mut ready).unwrap();
        assert_eq!(ready, [b'R']);
        let process = HeldProcess::pin(child.0.id()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        for number in 0..3 {
            let actual = process.inspect_fd(number).unwrap();
            assert!(actual.metadata().unwrap().file_type().is_socket());
            assert_eq!(linux::filesystem_type(&actual).unwrap(), 0x534f434b);
            assert!(linux::same_open_file(&actual, &socket).unwrap());
            let held = worktree_holder_proc::scopes::Held::pin(
                format!("/proc/{}/fd/{number}", child.0.id()), deadline).unwrap();
            worktree_holder_proc::scopes::qualify_object(&held).unwrap();
            assert_eq!(super::objects::identity(&actual).unwrap(), held.identity);
            assert_eq!(super::objects::mount_id(&actual).unwrap(), held.mount);
            let fdinfo = std::fs::read_to_string(
                format!("/proc/self/fdinfo/{}", actual.as_raw_fd())).unwrap();
            let flags = fdinfo.lines().find_map(|line| line.strip_prefix("flags:\t"))
                .map(|flags| u64::from_str_radix(flags, 8).unwrap()).unwrap();
            assert_ne!(flags & 0o2000000, 0, "native duplicate must be CLOEXEC");
            assert_eq!(linux::admit_request_fd(&process.pidfd, number)
                .unwrap_err().kind(), std::io::ErrorKind::InvalidInput);
            assert_eq!(super::objects::admit_request_fd(&process.pidfd, number)
                .unwrap_err().kind(), std::io::ErrorKind::InvalidInput);
            // An inspectable native socket is not the configured Docker
            // listener, and cannot authorize absence or activation by itself.
            assert!(listener::query(&actual).unwrap().is_none());
        }
        assert!(fixed_listeners(&process, deadline).unwrap().is_empty());
        assert_eq!(linux::inspect_process_fd(&process.pidfd, -1)
            .unwrap_err().kind(), std::io::ErrorKind::InvalidInput);
        // Wrong ancestry still vetoes inspection even though the retained
        // pidfd and standard sockets remain valid. A socket whose kernel peer
        // UID is not enrolled must also fail before executable admission.
        let mut wrong = HeldProcess::pin(child.0.id()).unwrap();
        wrong.process.parent = wrong.process.parent.checked_add(1).unwrap();
        let peer_socket = std::fs::File::from(OwnedFd::from(socket.try_clone().unwrap()));
        let peer_error = match super::client::Peer::attest(&peer_socket, 1, deadline) {
            Ok(_) => panic!("root socket peer must not satisfy UID 1 enrollment"),
            Err(error) => error,
        };
        assert_eq!(peer_error.to_string(), "unconfigured socket peer");
        let errors = [wrong.inspect_fd(2).unwrap_err(), peer_error];
        let request = super::super::Request {
            version: 2, nonce: "0123456789abcdef0123456789abcdef".into(),
            kind: super::super::Kind::Worktree,
            paths: vec!["/var/lib/holder-fixture/worktree".into()], store: None,
        };
        for error in errors {
            let observation = super::super::unknown(&request, &error);
            assert!(!observation.complete);
            let root = &observation.roots[0];
            assert_eq!(root.status, super::super::Status::Unknown);
            assert!(!root.complete && !root.references_complete);
        }
    }

    #[test]
    #[ignore = "requires isolated Linux root and native immutable-store ownership"]
    fn immutable_binary_wrapper_pair_binds_both_native_inodes() {
        use std::io::Read;
        use std::process::{Command, Stdio};
        use super::{ExecutablePair, objects};
        const LAUNCHER: &str = concat!(env!("HOLDER_EVIDENCE_DAEMON_PAIR_FIXTURE"), "/bin/dockerd");
        const ACTUAL: &str = concat!(env!("HOLDER_EVIDENCE_DAEMON_PAIR_FIXTURE"), "/libexec/docker/dockerd");
        struct Child(std::process::Child);
        impl Drop for Child {
            fn drop(&mut self) { let _ = self.0.kill(); let _ = self.0.wait(); }
        }
        let mut child = Child(Command::new(LAUNCHER).stdout(Stdio::piped()).spawn().unwrap());
        // Real exec boundary: the actual ELF signals readiness, not the launcher.
        let mut ready = [0; 1];
        child.0.stdout.take().unwrap().read_exact(&mut ready).unwrap();
        assert_eq!(ready, [b'R']);
        let live = objects::pin_magic(format!("/proc/{}/exe", child.0.id())).unwrap();
        let launcher = super::immutable_executable(LAUNCHER).unwrap();
        assert_ne!(objects::identity(&launcher).unwrap(), objects::identity(&live).unwrap());
        let exec_start = format!("{{ path={LAUNCHER} ; argv[]={LAUNCHER} ; }}");
        let pair = ExecutablePair::pin(&exec_start, LAUNCHER, ACTUAL, &live).unwrap();
        pair.recheck(&live).unwrap();
        // Exercise the production incomplete-census conversion with actual
        // native mismatches: neither pair can emit negative evidence.
        let request = super::super::Request {
            version: 2, nonce: "0123456789abcdef0123456789abcdef".into(),
            kind: super::super::Kind::Worktree,
            paths: vec!["/var/lib/holder-fixture/worktree".into()], store: None,
        };
        for mismatch in [
            ExecutablePair::pin(&exec_start, LAUNCHER, LAUNCHER, &live),
            ExecutablePair::pin(&exec_start, ACTUAL, ACTUAL, &live),
        ] {
            let error = mismatch.err().expect("mismatched pair must fail closed");
            let observation = super::super::unknown(&request, &error);
            assert!(!observation.complete);
            assert_eq!(observation.roots.len(), 1);
            let root = &observation.roots[0];
            assert_eq!(root.status, super::super::Status::Unknown);
            assert!(!root.complete && !root.references_complete);
            assert_eq!(root.unknown_reasons, vec![super::super::UnknownReason::ProcessIncomplete]);
        }
        assert!(pair.recheck(&launcher).is_err());
    }

    #[test]
    fn policy_identifiers_cannot_inject_jq_or_http() {
        assert!(identifier("managed-worker", false));
        assert!(identifier("registry.example/team/worker:current", true));
        for value in ["", "/worker", "worker\r\nX: y", "worker\" or true", "a/../b", "a//b"] {
            assert!(!identifier(value, true));
        }
        assert!(!identifier("team/worker", false));
    }

    #[test]
    fn response_requires_unambiguous_complete_json_bytes() {
        assert_eq!(decode_response(b"HTTP/1.0 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{}".to_vec()).unwrap(), b"{}");
        for response in [
            "HTTP/1.0 200 OK\r\nContent-Type: application/json\r\nContent-Length: 3\r\n\r\n{}",
            "HTTP/1.0 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nContent-Length: 2\r\n\r\n{}",
            "HTTP/1.0 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\n{}",
            "HTTP/1.0 404 Not Found\r\nContent-Type: application/json\r\n\r\n{}",
        ] { assert!(decode_response(response.as_bytes().to_vec()).is_err()); }
    }
}
