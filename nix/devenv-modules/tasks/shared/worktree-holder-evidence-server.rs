//! Fixed-policy server, with same-binary client modes compiled only by the client package.
#![deny(unsafe_code)]
#[cfg(not(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64"))))]
compile_error!("holder evidence server requires Linux x86_64 or aarch64");
use holder_evidence_protocol::{protocol, request, digest};
use worktree_holder_proc::objects;
use holder_evidence_mounted::{mounts, candidates};
#[allow(unsafe_code)]
#[path = "worktree-holder-evidence-privileged-syscalls.rs"]
mod linux;
#[path = "worktree-holder-evidence-server-auth.rs"]
mod client;
#[path = "worktree-holder-evidence-server-decode.rs"]
mod decode;
#[path = "worktree-holder-evidence-server-census.rs"]
mod census;
#[path = "worktree-holder-evidence-server-transport.rs"]
mod transport;
#[path = "worktree-holder-evidence-listener.rs"]
mod listener;
#[path = "worktree-holder-evidence-daemon.rs"]
mod daemon;
#[path = "worktree-holder-evidence-server-host-ipc.rs"]
mod host_ipc;
#[path = "worktree-holder-evidence-runtime.rs"]
mod runtime;
#[cfg(holder_evidence_clients)]
#[path = "worktree-holder-evidence-cli-client.rs"]
mod cli_client;
#[cfg(holder_evidence_clients)]
#[path = "worktree-holder-evidence-client-transport.rs"]
mod client_transport;
use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Read};
use std::process::ExitCode;
use std::time::{Duration, Instant};
use protocol::{Capture, Kind, Observation, Request, Response, RootEvidence, Scope, Status, UnknownReason};
const INITIAL_NAMESPACES: [u64;4] = [4026531837,4026531836,4026531832,4026531833];
const PRODUCER: &str = env!("HOLDER_EVIDENCE_PRODUCER_ID");
const POLICY: &str = env!("HOLDER_EVIDENCE_POLICY_ID");

fn bounded_input(input: impl Read, limit: usize) -> io::Result<Vec<u8>> {
    let mut bytes=Vec::new(); input.take((limit+1) as u64).read_to_end(&mut bytes)?;
    if bytes.is_empty() || bytes.len()>limit { return Err(io::Error::other("holder-evidence input bound")); } Ok(bytes)
}
fn host_identity(deadline: Instant) -> io::Result<(String,String)> {
    let machine=bounded_input(File::open("/etc/machine-id")?,33)?;
    let text=std::str::from_utf8(&machine).map_err(|_|io::Error::other("invalid machine identity"))?;
    if !protocol::hex(text.strip_suffix('\n').unwrap_or(text),32) { return Err(io::Error::other("invalid machine identity")); }
    // Hash exact fixed machine-id file bytes, including LF when present.
    let host=digest::digest(machine,deadline)?;
    let boot=bounded_input(File::open("/proc/sys/kernel/random/boot_id")?,37)?;
    let boot=std::str::from_utf8(&boot).map_err(|_|io::Error::other("invalid boot identity"))?;
    let boot=boot.strip_suffix('\n').ok_or_else(||io::Error::other("invalid boot identity"))?;
    if boot.len()!=36 || !boot.bytes().enumerate().all(|(i,b)|if [8,13,18,23].contains(&i) {b==b'-'} else {b.is_ascii_digit()||(b'a'..=b'f').contains(&b)}) { return Err(io::Error::other("invalid boot identity")); }
    Ok((host,boot.to_owned()))
}
fn unknown(request: &Request, error: &io::Error) -> Observation {
    let cause = match error.kind() {
        io::ErrorKind::PermissionDenied => UnknownReason::Permission,
        io::ErrorKind::Unsupported => UnknownReason::Unsupported,
        io::ErrorKind::TimedOut => UnknownReason::Capacity,
        _ => UnknownReason::ProcessIncomplete,
    };
    Observation {complete:false,process_count:0,task_count:0,receipt:b"incomplete-holder-observation-v1\0".to_vec(),roots:request.paths.iter().map(|path|RootEvidence {path:path.clone(),identity:None,complete:false,status:Status::Unknown,references_complete:false,references:Vec::new(),unknown_reasons:vec![cause]}).collect()}
}
fn collect<'a, 'nonce>(request: &'a Request, peer: &client::Peer, role: &'a client::SelfRole,
    survey: &'a std::cell::RefCell<census::ProcessSurvey<'nonce>>, deadline: Instant)
    -> io::Result<(Observation,candidates::CandidateSet,Option<client::Client>,client::PeerRoots,census::AliasSeal)> {
    // Lifecycle reconciliation retains one graph and its original budgets.
    // Restarting an arbitrary ENOENT would discard prior positives/uncertainty.
    let result = (|| {
        role.recheck(deadline)?;
        peer.recheck(deadline)?;
        collect_once(request,peer,role,survey,deadline)
    })();
    if result.is_err() { survey.borrow_mut().request_failed(); }
    result
}
fn collect_once<'a, 'nonce>(request: &'a Request, peer: &client::Peer, role: &'a client::SelfRole,
    survey: &'a std::cell::RefCell<census::ProcessSurvey<'nonce>>, deadline: Instant)
    -> io::Result<(Observation,candidates::CandidateSet,Option<client::Client>,client::PeerRoots,census::AliasSeal)> {
    let candidates=candidates::CandidateSet::pin(request,peer.uid,deadline)?;
    let peer_roots=client::PeerRoots::pin(peer,&candidates,deadline)?;
    // Store pinning opens roots only. Inventory starts ONLY after the original
    // collector's root and EX FLOCK OFDs have been authenticated and retained.
    let store_client=match &request.store {
        Some(store)=>Some(client::Client::attest_from_peer(peer,store,peer.uid,peer_roots.root(0))?),
        None=>None,
    };
    let mut census=census::Census::collect(request,&candidates,store_client.as_ref(),peer,role,survey,deadline)?;
    census.recheck(&candidates,store_client.as_ref(),deadline)?;
    candidates.recheck(deadline)?;
    peer_roots.recheck(peer,deadline)?;
    if let (Some(client),Some(store))=(&store_client,&request.store) { client.recheck(store)?; }
    peer.recheck(deadline)?;
    role.recheck(deadline)?;
    if Instant::now()>=deadline { return Err(io::Error::new(io::ErrorKind::TimedOut,"holder capture deadline")); }
    let (mut observation,aliases)=census.into_observation();
    peer_roots.bind(&mut observation)?;
    aliases.recheck(deadline)?;
    Ok((observation,candidates,store_client,peer_roots,aliases))
}
fn scope_receipt(response: &Response, receipt: &[u8]) -> Vec<u8> {
    let mut out=b"holder-evidence-scope-v2\0".to_vec();
    for value in [response.producer_id.as_str(),response.policy_id.as_str(),response.scope.requested_paths_digest.as_str(),response.host_id.as_str(),response.boot_id.as_str(),&response.capture.started_boot_ns.to_string(),&response.capture.finished_boot_ns.to_string(),&response.capture.expires_boot_ns.to_string(),response.nonce.as_str(),match response.kind {Kind::Worktree=>"worktree",Kind::Store=>"store"}] {
        out.extend_from_slice(value.as_bytes()); out.push(0);
    }
    out.extend_from_slice(receipt); out
}
fn serve_once(deadline: Instant) -> io::Result<()> {
    // Root and initial USER/PID/MNT/NET authority precede ALL candidate and
    // metadata pins. SelfRole authenticates immutable exe, '/' root/cwd and
    // socket/journal stdio; it is not an arbitrary whole-process waiver.
    let started=linux::boot_time_ns()?;
    let mut socket=linux::inherited_evidence_socket()?;
    let role=client::SelfRole::bootstrap(&socket,deadline)?;
    let uid=env!("HOLDER_EVIDENCE_UID").parse::<u32>().map_err(|_|io::Error::other("invalid compiled owner UID"))?;
    if uid==0 { return Err(io::Error::other("root is not an enrolled client")); }
    let peer=client::Peer::attest(&socket,uid,deadline)?;
    let input=transport::read_request(&mut socket,deadline)?;
    let request=Request::parse(&input,true)?;
    let survey = std::cell::RefCell::new(census::ProcessSurvey::new(&request.nonce));
    let mut closing_seal = "setup";
    let mut closing_store_pid = None;
    let result = (|| {
    let namespaces=role.namespace_ids();
    if namespaces!=INITIAL_NAMESPACES { return Err(io::Error::other("noninitial server namespaces")); }
    let (host_id,boot_id)=host_identity(deadline)?;
    let paths_digest=digest::digest(request.paths_receipt(),deadline)?;
    // Retain the entire process/resource graph and root/lease OFDs through emission.
    let (observation,pins,aliases)=match collect(&request,&peer,&role,&survey,deadline) {
        Ok((observation,candidates,store_client,peer_roots,aliases))=>(observation,Some((candidates,store_client,peer_roots)),Some(aliases)),
        Err(error)=>{
            // Never return an absence after partial coverage. Do not leak
            // foreign argv/env or pseudo-file contents in diagnostics.
            eprintln!("worktree-holder-evidence: incomplete census ({:?})",error.kind());
            (unknown(&request,&error),None,None)
        },
    };
    closing_seal = "pre-response-alias";
    if let Some(aliases)=&aliases { aliases.recheck(deadline)?; }
    let finished=linux::boot_time_ns()?;
    let expires=started.checked_add(protocol::TTL_NS).ok_or_else(||io::Error::other("boot clock overflow"))?;
    let mut response=Response {nonce:request.nonce.clone(),kind:request.kind,producer_id:PRODUCER.into(),policy_id:POLICY.into(),host_id,boot_id,capture:Capture {started_boot_ns:started,finished_boot_ns:finished,expires_boot_ns:expires},scope:Scope {complete:observation.complete,process_count:observation.process_count,task_count:observation.task_count,namespaces,requested_paths_digest:paths_digest,digest:String::new()},roots:observation.roots};
    closing_seal = "response-digest";
    response.scope.digest=digest::digest(scope_receipt(&response,&observation.receipt),deadline)?;
    // Validate our own structural invariants too: a census implementation may
    // never accidentally serialize an incomplete negative or an extra root.
    closing_seal = "response-validate";
    response.validate(&request,PRODUCER,POLICY,&response.host_id,&response.boot_id,INITIAL_NAMESPACES,&response.scope.requested_paths_digest,linux::boot_time_ns()?)?;
    closing_seal = "peer";
    peer.recheck(deadline)?;
    closing_seal = "self-role";
    role.recheck(deadline)?;
    closing_seal = "serialize";
    let output=response.serialize()?;
    // Final seal follows serialization too; unsupported/error/churn emits no proof.
    if let (Some(aliases),Some((candidates,store_client,peer_roots)))=(&aliases,&pins) {
        closing_seal = "retained-evidence";
        aliases.recheck_evidence(candidates,&request,store_client.as_ref(),deadline)?;
        closing_seal = "peer-roots";
        peer_roots.recheck(&peer,deadline)?;
        closing_seal = "store";
        if let (Some(client),Some(store))=(store_client,&request.store) {
            closing_store_pid = Some(client.process.pid);
            client.recheck(store)?;
        }
    }
    closing_seal = "transport";
    transport::write_response(&mut socket,&output,deadline)
    })();
    if let Err(error) = &result {
        let pid = match closing_seal {
            "peer" | "peer-roots" => Some(peer.process.pid),
            "store" => closing_store_pid,
            "self-role" => Some(role.pid()),
            _ => None,
        };
        census::report_response_failure(&request.nonce, closing_seal, pid, error);
        survey.borrow_mut().mark_global_failure("response-closing");
    }
    result
}
fn run() -> io::Result<()> {
    let mut arguments=std::env::args_os().skip(1);
    let mode=arguments.next();
    let lifetime=if mode.as_deref()==Some(OsStr::new("--serve-once")) { 90 } else { 110 };
    linux::bound_helper_lifetime(lifetime)?;
    let deadline=Instant::now()+Duration::from_secs(u64::from(lifetime));
    #[cfg(holder_evidence_clients)]
    if mode.as_deref()==Some(OsStr::new("--pnpm-client-v2")) {
        return cli_client::store_client(deadline);
    }
    if arguments.next().is_some() {
        return Err(io::Error::other("unexpected holder-evidence arguments"));
    }
    match mode.as_deref() {
        Some(mode) if mode==OsStr::new("--serve-once")=>serve_once(deadline),
        #[cfg(holder_evidence_clients)]
        Some(mode) if mode==OsStr::new("--client-v2")=>cli_client::worktree_client(deadline),
        _=>Err(io::Error::other("unsupported holder-evidence mode")),
    }
}
fn main() -> ExitCode {
    match run() {
        Ok(())=>ExitCode::SUCCESS,
        Err(error)=>{eprintln!("worktree-holder-evidence: unknown ({:?})",error.kind());ExitCode::from(1)},
    }
}

