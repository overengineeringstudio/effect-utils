# Task Organization

This directory contains devenv task modules organized by reusability.

Standalone Python helpers interpolated directly into Nix launchers live at the
root of `/nix/store`. Invoke these stdlib-only helpers with Python's `-P` flag:
otherwise the script directory becomes an import search path and imports may
enumerate the entire store before the helper starts. This applies to worktree
selection, pnpm store retirement, namespace init, Cargo release-profile extraction,
product composition, and the synthetic macOS app actions. It does not change
stdin/`-c` invocations or package-local sibling import contracts. Declarative
`PYTHONPATH` remains supported; no global `PYTHONSAFEPATH` is required.
`checks.<system>.worktree-tools-identity` exercises the actual immutable launcher
with a scoped `sitecustomize` observer and verifies its stale-publication guard.
The pnpm retirement suite also observes both interpreter starts across the real
maintenance-lease re-exec, verifying that `-P` survives with the lease fd intact.

## `shared/` - Reusable Tasks

These tasks are meant to be imported by other repos via the flake input:

```nix
# In another repo's devenv.nix
imports = [
  (inputs.effect-utils.devenvModules.tasks.check {
    checkQuickTypecheckTask = "repo:typecheck";
  })
  (inputs.effect-utils.devenvModules.tasks.lint-oxc {
    lintPaths = [ "src" "test" ];
    geniePatterns = [ "*.genie.ts" ];
    genieCoverageDirs = [ "." ];
  })
  (inputs.effect-utils.devenvModules.tasks.flake-lock-duplicates {
    lockfiles = [ "flake.lock" ];
  })
];

tasks."repo:typecheck".exec = "pnpm exec tsc --noEmit";
```

`checkQuickTypecheckTask` must name a task defined by the consuming repository;
`checkAllTypecheckTask` defaults to the same task. The module retains
`ts:check` as its compatibility default, while Buck-owned repositories should
select their own aggregate explicitly (for example, `buck2:quick` and
`buck2:all`).

pnpm source-input staging resolves `repos/<member>/...` with genie's
bootstrap-safe member resolver. The initiating workspace's `megarepo.lock`
selects the member source, not the potentially newer tracking symlink.
Explicit `GENIE_MEMBER_OVERRIDE_MAP` overrides have the same precedence as
genie imports. Materialize pinned sources with
`mr apply --worktree-mode commit --lock-sync off` before staging.

`mr:lock-sync-check` matches named Nix lock inputs to their exact same-repository
megarepo members. An unnamed input is accepted when its revision matches any
member of that repository, including several members at the same revision.
If none match, it reports `no-declared-revision`.

The check module also exports `config.effectUtils.buck2.aggregateExec`, taking
a task name and a list of Buck2 arguments (including the subcommand). Existing
consumers of `tasks/shared/check.nix` need no additional import:

```nix
env.BUCK2_BIN = "${inputs.effect-utils.packages.${pkgs.stdenv.hostPlatform.system}.buck2}/bin/buck2";
env.OTEL_SPAN_BIN = "${inputs.effect-utils.packages.${pkgs.stdenv.hostPlatform.system}.otel-span}/bin/otel-span";
tasks."bird:build".exec = config.effectUtils.buck2.aggregateExec "bird:build" [
  "build"
  "//flakes/bird:dist-package"
  "//flakes/bird:bird-candidate"
];
```

The helper preserves task tracing, the caller-root command span, event logs/build
IDs, pipeline spooling versus standalone ingest/export, and the Buck2 exit status.
`effectUtils.buck2.eventsPackage` defaults to the consumer's effect-utils input;
`effectUtils.buck2.prepare` optionally supplies repository-specific setup before
the command (for example, effect-utils' capability publication).

## Holder-evidence protocol library (inactive)

`shared/worktree-holder-evidence-protocol.nix { inherit pkgs; }` builds only
the std-only Rust v2 protocol library and its synthetic codec fixture runner.
It does not enroll a client, inspect processes, install a service or authorize
worktree/store removal. Parsing is not evidence of authenticated or fresh absence.
The strict codec, seven-field store request parser and in-process SHA-256 are
extracted from reviewed snapshot `baffe1f018f69e2984a1ecf51de73a4d72dc93d1`.
SHA-256 retains its interruptible deadline and stack-only padding; it no longer
imports the Linux subprocess runner.

The Rust entrypoint is `shared/worktree-holder-evidence-protocol-lib.rs`, with
public modules `protocol`, `request` and `digest`. Compile it directly with
`rustc --edition=2024 --crate-name holder_evidence_protocol --crate-type rlib`;
`rustc --edition=2024 --test` on the same file selects the unit test runner.
The Nix build runs those tests, links `shared/worktree-holder-evidence-codec.rs`
against that library and always compares the executable's generated stdout
byte-for-byte with
`packages/@overeng/megarepo/src/store/fixtures/worktree-holder-evidence-v2.jsonl`.
The nine-case fixture includes mounted-root references, incomplete positives,
exact task lifetimes, retained bytes and uncovered roots. Regenerate it only
through the Rust serializer, never by editing JSON or relabeling v1 bytes.
These fixtures are synthetic codec data,
not a live census qualification. The independent library test also asserts
the raw byte length, digest, case count and exact generated bytes.

From the repository root, with `generation_dir` set to an owned temporary directory:

```sh
rustc --edition=2024 -D warnings --crate-name holder_evidence_protocol --crate-type rlib \
  nix/devenv-modules/tasks/shared/worktree-holder-evidence-protocol-lib.rs \
  -o "$generation_dir/libholder_evidence_protocol.rlib"
rustc --edition=2024 -D warnings --crate-name holder_evidence_codec \
  --extern holder_evidence_protocol="$generation_dir/libholder_evidence_protocol.rlib" \
  nix/devenv-modules/tasks/shared/worktree-holder-evidence-codec.rs \
  -o "$generation_dir/holder-evidence-codec"
"$generation_dir/holder-evidence-codec" > packages/@overeng/megarepo/src/store/fixtures/worktree-holder-evidence-v2.jsonl
```

Update the raw length and SHA-256 pin in `worktree-holder-evidence-protocol-lib.rs`
from those generated bytes and remove the superseded v1 JSONL fixture.


## Native holder membership library (inactive)

`shared/worktree-holder-evidence-mounted.nix { inherit pkgs; allowedRoots = [ ]; }`
builds the native mounted-root and candidate-membership library after the pure
protocol and kernel libraries. It installs no server, client adapter or service.
An empty enrollment has no eligible candidates; production callers must supply
the same reviewed native enrollment as their server policy.

`NativeView` owns a complete `NamespaceSnapshot` over the authenticated task's
pinned mount-namespace FD, not its chroot-filtered mountinfo. The Linux 6.18
FD-selector syscall boundary binds NS_GET_MNTNS_ID, namespace cardinality,
bounded listmount/statmount records and their namespace IDs. It rejects
malformed, duplicate or incomplete records and rechecks the entire mount set,
task namespace and root in the same transaction. Unsupported APIs, permission
errors and changed views remain UNKNOWN; there is no mountinfo fallback.
`CandidateSet` matches component-scoped physical source membership, including
mounted roots, not mere textual mount paths or common hardlinks. Store inode
inventory is deferred until after the caller authenticates its original exclusive
maintenance lease; worktrees are never recursively inventoried. Ordinary terminal
devices have no candidate path and do not become protective unknowns.

A full-root task may retain an executable or descriptor from before mount-namespace
unshare: its original mount ID need not exist among the cloned task mounts.
Only for an absent task mount ID, native membership can use the already retained
enrollment namespace's exact mount/inode/path reopen proof. Both complete namespaces,
task aliases and literal mounts remain independently retained and rechecked.
Listed-but-hidden mounts and partial jailed roots do not take this path; objects
whose mount cannot be proven in either view remain UNKNOWN. The ignored
`candidates::tests::retained_pre_unshare_mounts_match_and_detached_mounts_remain_unknown`
fixture keeps the collector in its enrollment namespace while an owned target
thread unshares; it pins the target's actual TID resources through proc. Candidate
positive and outside-executable negative both undergo frozen final closure, then
an owned detached bind absent from both views must veto.

`CandidateView` inventories every mount at or below each candidate's physical
aliases, including covering-ancestor devices. `ScopeLedger` unions enrollment
and every captured task contribution, requires retained ownership and an empty
task-view cache before freezing. After freeze a genuine newly discovered task
may contribute a freshly captured view only if its devices are a subset of the
immutable frozen set; its captured/retained ownership is still charged. Device
expansion or an unretained contribution remains UNKNOWN.
The frozen-ledger diagnostic receipt names every device and its actual selected
mount contributions by retained namespace and mount ID. Covering-only growth is
therefore distinguishable from a candidate-descendant device; an absent native
origin is explicitly unknown rather than invented.
The census independently recloses every retained mount contribution, including
those belonging to a subsequently proven departed task. Departed contributions
close through their pinned namespace, root and mount objects without reopening
the exited task's proc entries; surviving tasks still require live root and
namespace binding checks. The caller re-proves departure around this retained
closure, and any namespace, location or mounted-reference change still vetoes.
The departure regression retains both a regular-file FD (`RetainedBytes`) and a
directory FD (`InUse`) in the surviving task, and checks both typed effects before
proving that a subsequent detached-mount change vetoes retained closure.

Response emission still recloses retained processes/resources, mounts, runtime,
candidate roots, aliases, final live-process coverage and memory classes after
serialization. A completed census is not permission to skip those checks.
Response-closing diagnostics identify the server/retained-evidence subseal and
known PID, preserving the original error kind/errno and at most 512 message
bytes encoded as hex. Final-coverage failures name the uncovered PID; native
backing errors retain their existing namespace/mount details. No check, veto
or freshness bound is relaxed by these diagnostics.
When that response-closing coverage scan finds a new live generation, the same
retained `Census` pins and fully captures it through the ordinary admission path:
cwd/root/FDs/maps, io_uring/fanotify/opaque-object vetoes and native mount coverage
are not waived. The original task/object/reference counters, positive references,
uncertainty and memory/descriptor classes survive. A successful admission causes
the response to be rebuilt, re-digested, re-validated, serialized and closed again
under the ORIGINAL 90s deadline and 120s expiry origin. It is not a whole-census
restart, a credential-based discharge, or an inference from quarantine mode.
`census-response-reconcile` records the pending count and cumulative counters.
Any capture, seal, capacity or convergence failure still HOLDs; only a fixed
point with all existing seals intact can emit a response. Native owned-cohort
controls cover a genuinely late clean process, a late traversable cwd holder with
independent mapped retained-byte evidence, and bounded
endless arrivals. They do not substitute for the root service's all-host window.


An internal-shmem exclusion applies only to a regular, unlinked tmpfs FD or
mapping whose device and mount ID equal the transaction's freshly retained
memfd witness and are disjoint from the complete scope-device ledger. Actual
store-inode membership wins before this exclusion. Detached/unlisted tmpfs
objects, detached directories and tmpfs mounted inside a candidate stay
protective; matching only the candidate root's device is insufficient.

A separate listed-native-mount proof may qualify an unlinked regular FD,
regular mapping, FIFO FD or directory FD only through its actual pinned native
mount root. Device/filesystem/mount identity and the existing filesystem
allowlist still apply. Directory traversal/parent authority requires the
independent conservative dircap qualification; inode exclusion never discharges
`..` or directory capability authority.

A regular unlinked FD or file-backed mapping can also be native **Empty** on
the candidate's own filesystem when its actual listed mount is a covering
ancestor, not inside a candidate. This requires stable live dev/ino/mount ID,
zero links at opening and closing, the existing native-filesystem allowlist,
and a pinned matching mount root. Opaque/deleted or absent roots, roots inside
candidate native paths, and mountpoints under any candidate alias stay HOLD.
Every retained native graph, including covered records in foreign namespaces,
must also exclude the object's device beneath all candidate aliases; own-view
covering geometry cannot waive a descendant hazard added by another view.
Overlay/FUSE/proxy rules, store positives and directory authority are unchanged.
There is no invented root-relative reference or retained-byte attribution.
The root-only numeric observation counter is not a unique-inode or byte count.
Neither this proof nor an FD/mapping batch containing it is memoized:
`O_TMPFILE` can acquire a link, so every later phase must read the live pin.
After relinking, its old anonymous dentry may lack a coordinate and become
UNKNOWN rather than positive, even for a new non-candidate link. That is a
deliberate availability cost; it must never replay its former Empty. A fresh
FD through a candidate link remains ordinary RetainedBytes evidence, and the
candidate directory FD independently remains InUse.

Mapping repair diagnostics report numeric old/fresh ranges and added/removed
ranges plus seen/new `(dev, ino, mount ID)` identities from already captured,
charged pins. `/proc/PID/map_files` contains file-backed mappings, not anonymous
heap/stack/VDSo ranges. The diagnostics neither exempt map churn nor recapture
extra pins; the original three repair passes and all closing seals remain.
Initial incomplete mapping captures also emit bounded stage diagnostics: at most
32 records plus one truncation marker per worker thread. These identify numeric
map-files ranges, original readdir/open/fstat/mount-ID failures and any known
backing identity. A separately labelled readlink reprobe and bounded 4MiB maps
re-read report exact-range/overlap presence and numeric backing device/inode,
never foreign path contents. Supplemental reads take no new object pins, cannot
qualify a failed capture, and never extend the original deadline or budgets.
A fixed regular inode, FIFO, or unlinked native directory FD may use an
inode-specific ancestor-only proof: its device differs from every actual
candidate root, and every enrolled and retained native graph excludes that
device at or below every candidate alias, including covered kernel mount
records. An unlinked directory cannot gain entries; only its own inode membership
is discharged. A candidate bind alias retains the candidate device and stays
positive; a different-device descendant mount, even covered, vetoes exclusion.
Final fixed-object closure rechecks native backing identity and repeats the
candidate-root/descendant alias-graph proof, even if its device was absent from
the directory ledger at opening. A later covering-only contribution is not a
backing change; a later descendant still vetoes the earlier negative.
Conservative dircap/shmem ledgers remain unchanged, and directories never use fixed-descriptor exclusion. Exact store
positives, same-filesystem candidate protection, overlay/FUSE protection and the EROFS block-device
requirement remain unchanged; this is not a generic deleted-object exemption.
The fixed-object proof derives an append-only positive descendant-device hazard
index from the enrolled graph and each immutable retained graph exactly once.
Every lookup checks the original deadline and indexes newly retained views before
admitting absence. Covered records remain hazards; native graph/root closure is
still mandatory through emission. A real late foreign-namespace hidden bind
extends the index and vetoes an earlier negative without changing the old graphs;
repeated lookups perform no additional native graph scans.
Pure graph/path/set loops sample that same deadline on the first and every 64th
work item and at exit; entry/exit lookup checks and all native I/O/final seals
remain. This bounds unchecked computational work without extending proof time,
even on a host whose clock reads are slow. Indexed lookups reject expiry too.

A linked regular FD, mapping or executable whose mount is absent from its current
graph may recover coordinates from another actually retained origin graph.
Exact mount/device/filesystem identity, a pinned native mount root, full-current-
root guards, canonical reopening of the same held inode and origin pre/post seals
are required. The origin root remains retained through final closure. Missing
origins and listed-but-hidden mounts remain protective; ordinary native candidate
membership still wins, including an inherited candidate hidden by a later cover.


Text mount roots share the native `NamespaceRoot` type. Valid nsfs namespace
object names are not pathnames and cannot produce backing coordinates; actual
native filesystem/object identity remains required separately. Ordinary relative
roots, including overlay roots, remain errors. Runtime path-specific checks
require `NamespaceRoot::path()` rather than treating an nsfs object name as `/`.

The real `internal_memfd_bind_is_einval_and_preserves_frozen_scope` fixture
asserts exact bind-mount errno EINVAL, rather than skipping an impossible
construction. Linux 6.18.62 `fs/namespace.c:2984-3018` rejects an unmounted
internal source through `may_copy_tree`/`__do_loopback`; `fs/mount.h:131-134`
excludes `MNT_NS_INTERNAL` from mounted roots.

EROFS is native only for exact magic `0xe0f5e1e2` and a nonzero Linux block-device
major; nodev/fscache/on-demand variants remain protective. Overlay and FUSE
are never admitted by this rule. Real VM cases cover both an EROFS-held
candidate file and an unrelated EROFS file, plus an overlay-held veto.

The mounted builder exports `libexec/worktree-holder-mounted-tests`.
Its optional `ownedVmClassDiagnostics` defaults to false and only enables
static test-guest failure-stage labels, not foreign path disclosure. The jailed
namespace regression constructs its mounts as a test oracle, then enumerates
and compares them at the helper's actual four-capability production profile
without CAP_SYS_ADMIN or setns. Privileged ignored cases must run in the sole
joint consumer VM; merely building their runner is not qualification.

Proc anonymous-kernel-object qualification is a closed, exact-name typed
classifier, not a blanket anon_inodefs exemption. BPF map/program/link, BTF,
BPF statistics leases, eventfd, timerfd, signalfd, epoll, inotify, pidfd,
userfaultfd and perf_event are non-path objects in the accidental-breakage
model; a bpffs pin remains a separate filesystem path. io_uring, fanotify,
bpf_iter and every unrecognized spelling remain protective UNKNOWN.
Ordinary PTY/terminal qualification is unchanged.

The classifier and unapproved-emitter inventory regressions are promoted from
frozen source `93eaf04e0115d3390f70ebd9aec2baaf2c5e6218`. The inventory is a
reviewed Linux 6.18.62 snapshot, not permission to admit future kernel names.
The ignored `tests::actual_nonpath_eventfd_and_registered_io_uring_veto`
fixture uses real eventfd and io_uring descriptors, registers a candidate file
in the ring, closes its ordinary descriptor, then requires the ring veto.
The ignored
`tests::actual_unregistered_inflight_read_is_not_excluded_by_zero_user_files`
submits a real unregistered FIFO READ, closes the ordinary candidate descriptor,
observes `UserFiles: 0`, `SQEs: 0` and `CQEs: 0` while the request still owns the
file, requires the ring veto, then completes the request with an owned FIFO write.
Zero registered files are not a negative membership proof. Linux 6.18
[`io_uring/fdinfo.c`](https://github.com/torvalds/linux/blob/v6.18/io_uring/fdinfo.c)
documents imprecise active queue counters, enumerates only the registered file
table and exposes poll opcodes without file identity. Its trylock may omit ring
details entirely; this is not complete, independently counted in-flight-file
coverage with a closing seal. No fdinfo text-path or zero-counter waiver exists.
Empty queues, empty registration tables and absence of io-wq workers also do
not exclude already-consumed linked requests. An asynchronous READ can retain
a linked OPENAT until completion after both SQEs have left the submission
queue. The candidate descriptor does not exist yet for the FD census to find.
Closed-descriptor proofs cover already-opened transient inode references, not
such future path resolution; this class therefore remains protective UNKNOWN.
The proc builder installs its compiled runner at
`libexec/worktree-holder-proc-tests`; it does not execute ignored tests.
The real `tests::actual_loaded_btf_is_nonpath` fixture loads BTF without a
program; `tests::actual_bpf_stats_lease_is_nonpath` opens a statistics lease.
Both require disposable root Linux VM qualification, as does the eventfd /
registered-io_uring fixture. Test-only BPF privileges do not expand the helper's
production capability set. Unit/build success is not kernel or census proof.

Retained-object mount IDs come directly from `statx(AT_EMPTY_PATH,
STATX_MNT_ID)` on the pinned descriptor, not repeated allocation/open/read/parse
of `/proc/self/fdinfo`. The returned mask must include the requested field;
unsupported or failed calls remain errors. Internal shmem mounts legitimately
report legacy ID zero, exactly as fdinfo does; zero is preserved, not interpreted
as missing. This is the legacy mount ID, never `STATX_MNT_ID_UNIQUE`. The proc runner
compares actual root/proc/device/nsfs/socket/shmem/pidfd results with fdinfo.
This reduces repeated metadata work without omitting any task, resource,
candidate alias, literal mount or final namespace/generation closure.

Resource collection and recheck authenticate the selected task's complete
resources, namespace and generation plus its leader before/after. They do not
rescan every sibling for every task: callers must close the full process group
before and after each resource phase. Production discovery and census group
seals enforce that obligation, including all final selection/resource closure.
Standalone task calls open a fresh bounded descriptor epoch, authenticate the
selected task's actual files class (including member generations/credentials),
and close its FD pair after its root/cwd/executable/maps checks. They do not
admit or finalize a batch: an unrelated sibling namespace change can leave that
selected task valid but must still veto `resource_phase`, `finish_resource_phase`
and the caller's complete `ProcessScope::recheck`. Files-class equality never
supplies another logical task's native namespace view. Any descriptor uncertainty
that requires the full-process closing witness still requires every original
task context and all complete-process seals; standalone calls cannot waive them.
A currently authenticated live leader disproves whole-group termination without
a sibling scan; terminal leaders retain the complete slow-path proof. No task,
UID, resource, sibling namespace or final seal is omitted. The ignored real
`tests::actual_large_group_task_resources_require_final_sibling_closure` fixture
collects/rechecks 64 owned target threads, then requires a sibling namespace
change and a newly born task to veto complete-group closure.
Live-task loops use positive presence of the original task generation, not a
complete sibling-directory departure scan for every live TID. Only an actual
missing-task read enters the original retained-leader absence proof. Reused
generations, denied/opaque reads and unprovable absence HOLD. All complete group
membership, credentials, namespace and generation seals remain at their existing
boundaries; positive presence alone never authorizes a negative process result.
Membership departure accounting is per round, with an append-only
`departure_charged` flag for each captured task. A newly witnessed departure
makes that round ordinary; its flag is set only when the ordinary budget is
actually charged, including error outcomes. A departure sealed before the round
remains uncharged until a round accounts for it. Once charged, that historical
departure does not prevent later all-shared births from using the exempt
allowance. An uncaptured disappearing TID always makes the round ordinary.
Full native task capture and retained pins remain required; the cumulative
ordinary-three/exempt-sixteen limits, generation seals, original deadline and
proof obligations are unchanged.

Descriptor stability belongs to the retained process, not each logical TID.
Native `KCMP_FILES` equality partitions its actual descriptor-table contexts;
each qualified class shares immutable O_PATH pin snapshots and retained repair
history without duplicating kernel FDs. A process resource phase has the existing
five-pass unpublished pair-repair budget, shared across its classes. Physical
tables are captured/sealed by class, with a final class seal after all logical
task views ran. Task generations/credentials and class membership are re-proven
at collection and every final closure; a changed or unprovable shared class HOLDs.
Unavailable initial kernel proof means independent capture, never assumed sharing.
Within an explicit batch, native files-class comparisons run at admission before
the first class use and at final physical closure. Intermediate complete-group
seals still recheck every task's membership, generation, credentials and namespaces;
they do not redundantly compare the same entire files class for every boundary.
Standalone selected-task phases bracket their physical FD work with their own
class admission/final proof. Final descriptor closure replays borrowed iterators
over retained resources without allocating/copying a temporary per-TID vector.
Root/cwd/executable/maps and native mount membership remain per task, including
private/unshared contexts. Every task still classifies its logical FD references
in its own native view; FD pin and table-seal sharing grants no namespace authority.
Every observed/failed-pass pin remains retained and must prove native-negative
before table replacement can close; candidate positives, proxy/opaque objects
and failed capability proofs stay
protective. An enumerated FD that vanishes before first pin is retained as
explicit uncertainty, never as an empty/negative slot or an outer ENOENT retry.
Missing-before-pin uncertainty or exhaustion of the pair-repair budget invokes
the bounded process-local closing witness: at most three follow-up process
passes capture every live task's root/cwd/executable and mappings, and each
kernel-qualified FD class once, using all actual task/native mount views.
The final physical-class seal uses that same witness for typed pair exhaustion,
not just raw missing/interrupted errors. The five pair repairs reset per resource
phase, including response closure; the three process-closing passes remain
lifetime-cumulative and neither fallback nor diagnostics refunds either allowance.
The native final-class control spends all five repairs on real retained,
native-negative pipe snapshots before requiring that existing closing witness.
Response-round and failing-process budget diagnostics expose convergence and
exhaustion without changing the original deadline or any seal.
Every retained object, including all earlier incomplete passes, must prove
native-negative; the successful complete pass must reclose every resource table,
task generation, credentials, namespaces and whole-process membership. No
thread-group resource sharing is assumed. Prior pins and per-task native views
survive until emission and are requalified at final closure. The original
root/cwd/executable/mapping seals also remain required. A formerly seen candidate
vetoes closure even if its numeric slot subsequently vanishes or is reused.
Persistent uncertainty, missing native provenance, opaque objects or exhausted
closing bounds remain UNKNOWN/HOLD. No PID/name/path-prefix
waiver exists. A stable strict table still closes both enumerations and every
retained slot identity. Only a failed pair may enter a bounded non-path pair:
enumerate E1 and freshly pin **every** current occupant, including slots whose
old pin was a socket/pipe. Retain and cumulatively charge the whole physical
table before native qualification; every fresh and historical pin must prove
native-negative in the actual task view. Only pipefs/sockfs magic or an exact
closed `NonPathKernelObject` on anon_inode_fs may waive changed/closed/added
slots. This is not a file-type exemption: filesystem FIFOs, sockets, device
nodes, namespace custody, directories and file/memfd churn remain strict.
The closing enumeration E2 must be a subset of the numbers pinned in E1;
new numbers consume the existing bounded retries, while an enumerated but
unobserved ENOENT stays HOLD. A final class repair also replays its new retained
table in every logical member's own view before process closure. Task,
namespace, KCMP, whole-group, mount, memory and alias seals are unchanged.
No PID/comm or daemon schedule grants an exemption. In-flight SCM_RIGHTS and
socket→candidate→socket changes wholly between per-slot observations remain
the existing managed-cooperative sequential-snapshot residual, not covered by
this repair. Exhaustion remains UNKNOWN/HOLD under the original deadlines.
Additional pins share the existing transaction-wide physical object bound;
pointer-shared snapshots are charged/counted once even when adopted by a closing
witness. The receipt separately reports physical retained objects/ordinary FD
pins and logical per-task authenticated table slots; shared tables do not merge
task references or candidate effects.

An E1 slot can also be **observed non-path and then closed**: immediately before
its native open, read its link through the same pinned task scope. Only if that
open itself returns ENOENT may an exact bounded kernel spelling discharge the
closure: `socket:[decimal]`, `pipe:[decimal]`, or precisely
`anon_inode:[eventfd]`, `[timerfd]`, `[signalfd]`, `[eventpoll]`. The full string
must match, with ASCII u64 decimal socket/pipe IDs and no suffix or invalid UTF-8.
This closed-label list is deliberately narrower than pinned-object classification:
pidfd/pidfs, BPF, perf, inotify, userfaultfd, io_uring, fanotify, memfd, namespace,
unknown and filesystem-path labels cannot discharge an ENOENT open. A failed or
unobserved readlink also keeps an ENOENT open HOLD. A successful native open wins
over every readlink outcome, including an earlier failure: qualify and retain
that actual occupant, never preserve stale label uncertainty. Metadata or mount-ID
failure after opening retains and charges the native pin and stays HOLD.
An unresolved failed open reports the first slot, task generation, pin errno/kind,
readlink success/errno/kind and typed anonymous-object class; no path text is logged.
The retained physical snapshot records and cumulatively charges each discharged
slot's kind and task generation. It grants no authority to another epoch.
The root-local scope-digest receipt commits to at most 64 detail records, with
the full pointer-deduplicated total, emitted count and explicit truncation flag.
Its added section is capped at 8 KiB and rebuilt in retained-graph order on each
response attempt. Only its digest crosses the socket, never these metadata bytes.
The observation count is separate from actual FD-pin accounting and grants no
proof authority.
Closed slots are **not** added to E2's pinned-number set: reappearance still
requires another existing bounded pass. Task/member/view/selection/final seals
and all budgets remain unchanged.

A candidate opened and closed between the readlink and failed open is the same
accepted between-read/last-read residual as before. An escaped new-number FD is
caught by E2 or the next full capture; receivers and forked children still need
ordinary global admission. In-flight SCM_RIGHTS remains explicitly outside the
sequential observation model, not a new credential or holder exemption.
Native controls cover all six admitted classes, successful candidate reuse,
an actual readlink-ENOENT gap followed by a successful benign or candidate pin,
a gap still absent at native open (HOLD), new-number escape, excluded live
kernel/path objects, object-budget charging and pair exhaustion.
The post-open metadata-error control injects an error at its
classifier boundary after a genuine native open; it does not claim a naturally
occurring kernel stat failure. The full exclusion spelling matrix is pure policy
coverage; notably io_uring creation stays fleet-disabled, not enabled for testing.

Mappings use a separate transaction-owned, bounded native memory-class registry.
Only generation-sealed `kcmp(KCMP_VM)==0` admits sharing, including an actual
CLONE_VM task outside its owner's thread group; a thread-group ID alone is
never proof. Snapshots and bounded repairs retain shared native pins, charge
physical objects once, and close their map table once per class/resource phase.
Each alias is rechecked natively, and representative handoff requires retained
generation/departure witnesses. Denied optional sharing falls back to independent
complete captures; an established class that no longer closes stays protective.
Root/cwd/executable/FD proofs and task-specific candidate/backing context remain
independent: shared address space does not imply shared filesystem context.
Real clone/vfork, fork/exec controls and multi-thread candidate mappings exercise
native class sharing, unique physical charges and every task's positive effect.
Complete-process closure checks only that process's own logical memory aliases,
including their selected/representative native generation and sharing proofs.
It does not rescan every foreign member of a globally shared class. Callers
sharing a `MemoryClasses` registry must also close the complete registry at each
transaction boundary. Census does so after global selection/resource seals,
then transfers the same retained registry into the emission seal, which repeats
the complete native closure unconditionally. No epoch or earlier success waives
this final proof. A real 33-process shared-VM regression bounds local and global
member work independently and requires foreign exec to veto both foreign-local
and global closure while preserving every retained candidate-positive pin.


Expensive mapping membership vectors may be reused only within one proof phase
after additionally proving `KCMP_FS`, all UID fields, retained namespace/root/
cwd/executable identities and the same mapping snapshot generation. Every alias
recloses its own and the representative's actual native mount graphs; namespace
identity alone is insufficient. Conservative ledger growth or collection-to-
closing transition invalidates earlier eligibility. Context witness pins reserve
the same global physical-object budget before retention. Logical per-task
candidate effects remain separate, and denied context sharing uses complete
independent classification. Actual shared-VM/split-FS and thread `CLONE_FS`
unshare controls exercise this boundary; a cached negative is never authority.
Raw mapping repair and closing-witness proofs use the same native batch boundary
and context-qualified vector cache, never a second negative cache. Every returned
mapping outcome must still prove native absence; candidate positives or proxy
requirements veto repair even on cache hits. Generic typed callbacks retain a
complete per-pin fallback. Task lookup is append-only and constant-time without
replacing generation checks. Physical mapping qualification is retained once
per charged snapshot, including departed aliases; actual repaired-map/split-FS
controls count the native proof work and preserve a cached-positive veto.

FD membership vectors use this same qualified `MappingContext` boundary for
initial logical collection, raw descriptor repairs and final logical recheck.
The exact retained physical FD snapshot owns its files-class collection
generation and prevents pointer/inode ABA. Reuse additionally keeps the
conservative MM/snapshot requirement, all credentials/namespaces/root/cwd/exe,
native `KCMP_FS`, current ledger revision and collection/closing phase.
Only immutable kernel object qualification is retained across phases; candidate
membership is proved afresh at closure. Per-task slot/OFD exemptions, positive
alias proofs, reference identities and closing witnesses are never shared.
A real shared-FILES fixture with one thread in a different mount namespace
requires separate verdicts. Closing a real shared FD drives the production
repair/witness path; retained candidate positives still veto raw repair.
Historical tables without the other members' own resource contexts keep the
independent per-pin witness proof, never a selected sibling's batch context.

The ignored real
`candidates::tests::actual_fd_snapshot_repair_preserves_positive_unknown_and_final_seals`
uses an owned exec'd FD mutator and frozen native candidate coverage. It exercises
initial capture, two late noncandidate repairs, a closed candidate FD veto,
io_uring rejection, five-pass pair exhaustion and bounded process-closing
exhaustion without foreign lifecycle changes. Source/build success is not
execution of this kernel fixture.
The ignored `scopes::nonpath_descriptor_pair_tests::actual_*` controls reexec
an owned target with real shared files_struct tasks, replace a pipe slot using
real kernel FDs, retain and charge successful repairs, and reject candidate
reuse (including a later closed candidate), listed-but-unobserved disappearance,
memfd churn and newly numbered candidate FDs. Endless new pipe numbers exhaust
the original cumulative pass budget rather than restart it. These are owned
kernel controls, not an authenticated whole-host completion claim.
The ignored proc regressions
`tests::actual_vanished_before_pin_full_process_negative_closes`,
`tests::actual_vanished_slot_preserves_current_and_prior_candidate_pins`,
`tests::actual_vanished_slot_reuse_to_candidate_or_opaque_holds` and
`tests::actual_vanished_before_pin_process_instability_is_bounded` reexec an
owned FD mutator and deterministically close a real enumerated slot before its
first pin. They cover closed-negative acceptance with all-task proof, current
and formerly pinned duplicate candidate vetoes, reuse to candidate/io_uring,
and the initial capture plus three-pass bound. They do not model adversarial
queued SCM_RIGHTS capability transfer; the managed-cooperative boundary is
unchanged, and pathname renaming is not proof that a queued inode capability
has disappeared.
The additional ignored proc tests
`tests::actual_shared_files_class_captures_once_and_qualifies_every_task`,
`tests::actual_private_files_class_keeps_candidate_and_membership_mutation_holds`
and `tests::actual_process_stable_pair_exhaustion_uses_closing_witness` use the
same owned exec fixture. They require real KCMP_FILES proof, verify one physical
capture/charge with every logical task checked, preserve a private files_struct
candidate, reject later unshare despite equal FD contents, and force the original
pair-repair budget to exhaust before a successful process-closing fallback.
`tests::actual_large_shared_group_phase_proof_work_is_linear` extends that owned
exec fixture with 128 ready, joined-on-exit threads. It requires actual KCMP_FILES
equality rather than assuming thread sharing, and counts real kernel-operation
boundaries: one physical capture, three physical FD pair seals, two class
comparisons per nonrepresentative and eight complete task-list enumerations
across four group boundaries, independent of the logical TID count. Every actual
task still receives native inode qualification and generation/credential/namespace
checks. These are deterministic work counts, not timing assertions or higher caps.

Ordinary mapping captures preserve duplicate map_files names and every pinned
object as observations, not as a stable VMA snapshot. A changed or reused range
requires a fresh native-negative mapping capture with before/after membership,
inode/mount and task-generation seals. At most three recaptures are shared by
the retained process across all tasks and phases. Old and replacement pins
survive, and every newly retained object receives a cumulative budget charge;
positive, UNKNOWN, permission and unsupported results cannot be repaired away.
The ignored real MAP_FIXED fixtures cover native-negative replacement, an old
candidate that remains protective after replacement, and a newly mapped candidate.

Native backing-location failures retain fixed bounded phase labels and numeric
errno, reference kind, file type, link count, device, mount ID and filesystem
magic; never foreign paths or contents. Missing mounts, partial roots,
identity/seal differences, deadlines and failed coordinate reopens remain
errors; these diagnostic facts do not prove backing disjointness.

Registered candidate views are immediately owned by the transaction, including
views and partially acquired coverage interrupted before task completion.
The collection cache and successful coverage share those native pins rather
than copying them. Retained-only graph checks preserve departed task views;
each successful task still requires its existing live or native-departure
closure. An inventory that cannot freeze returns global UNKNOWN before any
closing negative is attempted; no counter-only ownership repair is accepted.

Native daemon descriptor inspection accepts standard descriptors too, then
independently qualifies their native socket/object identity. It is separate
from request root/lease admission, which still rejects descriptors 0, 1 and 2
both initially and on recheck. Inspectability alone grants neither listener
admission nor request authority. Activation listener discovery uses one bounded
opening/closing FD census per process. An unread opening slot may disappear only
if closing proves its absence; retained listener positives cannot disappear.
All observed socket OFDs are pinned and compared with helper-local KCMP, and
fixed bindings still require SIOCUNIXFILE. New numbers (including listener
duplicates), changed/reused sockets, continuing churn, or changed process seals
yield UNKNOWN. Native ignored controls exercise real child-owned FD closure,
slot reuse, listener duplication, new sockets, and process departure.

A process failure does not terminate the survey of other processes. Unproven or
unvisited processes and any failed global process-set/root/final seal keep the
entire result UNKNOWN; no partial negative authorizes removal. Private bounded
journal lines use `worktree-holder-evidence: census-process` with validated
`nonce`, compiled `producer`, TGID (`pid`), `uid`, `tasks`, `phase`, static `reason`,
`native_cwd` and `native_maps`. Diagnostic negatives require actual native proof
and closing seals for every corresponding task context, never a daemon/UID rule.
A separate `census-global-failure` record names the failed global seal and retains
its error kind, syscall errno and bounded error bytes. It is not an aggregate of
the per-process failures; either kind of failure independently keeps UNKNOWN.
The terminal `census-summary` reports unique-TGID `discovered`, `visited`, `proven`,
`failed`, `unvisited`, `truncated`, `global_failure` and `outcome`. `visited` means
a final local proof or a recorded failure, not provisional capture; deadline-left
processes remain unvisited. The guard emits only after response handling finishes,
with `terminal=true`. Setup failure has unknown discovery/unvisited counts, not
an empty proven host; capped failure records set `truncated=true`. These logs
contain no argv/environment/file contents and are diagnostic, never authority.
Each retained process failure also emits `error_hex` (at most 512 original
error bytes) and `error_truncated`. The first failure's static classification
and detailed text remain paired; later status merges cannot replace it. These
diagnostics share the existing 64-process record cap and do not affect UNKNOWN.
Process-scope failures also emit immediate `census-process-scope-failure` and,
when the scope was acquired, `census-descriptor-budget` events. Both carry the
validated `nonce`, compiled `producer`, `phase` and numeric `pid`, including
initial capture, closure, selection, response closing and task reconciliation.
These immediate diagnostics precede failure deduplication and the 64-process
summary cap, so a later rejection is not replaced by the first failure's text.
An unavailable discovery scope reports `scope_available=false`, not zero usage.
The budget event retains `start`, `epoch`, `pair_used`, `pair_limit`,
`closing_used` and `closing_limit`. `membership_diagnostics_hex` is hex-encoded
Debug text of the exact recorded tuple `(ordinary_used, ordinary_limit,
exempt_used, exempt_limit, round_records)`. `closing_events_retained` and
`closing_events_omitted` report the bounded closing ledger's counts. Each retained
record is emitted separately as `census-closing-event`, with the same validated
`nonce`, compiled `producer`, `phase`, `pid`, `start`, zero-based `index` and
hex-encoded Debug `record_hex`. At most 64 records with 256-byte causes are
retained; every retained closing/class-seal cause and descriptor-pair round
observation is emitted without additional truncation. Splitting the records
keeps individual events below journald's 48 KiB line limit instead of packing
the entire ledger into one oversized field. Hex fields are whitespace-free,
contain no raw paths, and preserve the recorded native trace rather than
rerunning membership tests.
The records remain in nonce/producer-authenticated journal exports; they do not
extend the response wire format, grant proof, change classification or checks,
refund budgets, or alter the original deadline or any proof policy.
For unrecognized FD readlink-target diagnostics only, raw names must match the
complete ASCII grammar `[a-z_]+:\[?[A-Za-z0-9_]{1,32}\]?` (each bracket is
independently optional). Every other target is represented as
`sha256:<64 lowercase hex digits>` over its exact original bytes; a deadline or
digest failure reports `sha256:unavailable`, never the target. No raw foreign
path, whitespace, control byte or non-ASCII target is emitted through this
diagnostic. This rendering grants no classification/proof authority and does
not change the existing sealed process `comm_hex` diagnostic.
Failure records include first-observed `comm_hex`, start and proc identity only
when sealed against the retained first-sighting pidfd. Failure-time exit does not
substitute a later numeric PID's name. Descriptor and mapping-closing context
retain their typed native causes: ENOENT/ESRCH and native mapping-generation
churn may enroll retained-pidfd departure reconciliation. Mapping membership,
object, incomplete-capture and closing changes remain UNKNOWN while the owner
lives; exhaustion still preserves every old/replacement pin and the same budget.
Arbitrary interruptions or matching error text are not native lifecycle evidence.
Changed-reference diagnostics distinguish fd slots from root/cwd/exe seals and
record old/new device, inode, mount ID, file-type bits, filesystem magic and a
closed anonymous-kernel-object enum, never foreign paths or pseudo-file contents.
Failed optional diagnostic reads supply no proof and leave the Interrupted veto
unchanged. Sealed arrival metadata includes `ppid_at_first_read`; failure logs
also report whether that numeric parent was proven in this census and its known
captured start time. These parent fields are diagnostic, not ancestry authority.
Outer errors stay non-retryable and retained capabilities require qualification.
Permission, unsupported and opaque failures remain
UNKNOWN; no budget is refunded. Departures are reconciled after the final
admission batch as well as before it.
Closing captures retain their lifetime limit of three: successful retained
passes count, and changing resource phases does not reset the budget.
Exhaustion remains typed `process-closing-budget` UNKNOWN and now reports the
phase epoch, lifetime `used-at-entry`, current `attempted`, cumulative
`succeeded`, `missing-capture`, `task-seal`, `class-seal`, and last native seal
error through the bounded failure detail above. Native controls
`actual_incomplete_closing_pass_then_stable_followup_retains_budget`,
`actual_successful_closing_passes_remain_lifetime_bounded_across_phases`, and
`actual_closing_slot_seal_churn_is_bounded_and_diagnosed` cover these boundaries.
The exact observed ARM closing-exhaustion cause remains unknown until the next
authenticated census exposes these fields; no cap increase or reset is implied.
The closing selection scan emits `census-late-arrivals` with `count`, `logged`,
`departed`, `unproven`, `truncated` and `complete`, and bounded
`census-late-arrival` detail records, all with the validated nonce and compiled
producer. It counts every uncaptured generation enumerated within the original
deadline and task bound rather than stopping at the first. Detail uses the
existing 64-record production log bound; counts and native witness acquisition
continue beyond it. `complete=false` means the count is only a lower bound.
Detail contains bounded hex `comm`, start time and pinned proc dev/inode/mount
identity only after native generation/exit seals; a failed metadata read leaves
identity/comm unknown, not absent. A late generation is discharged by its retained
first-sighting pidfd becoming exit-ready with no live numeric-PID replacement, or
by native `pidfd_open(pid, 0)` returning ESRCH plus a mandatory absent `/proc/pid`
re-pin. Every other acquisition error stays UNKNOWN. The latter proof is
conditional on the unchanged final global selection and post-serialization
`/proc` seals; it never supplies a witness covering a reused numeric PID and
never erases an earlier generation's failure. `census-late-departure` reports
the native proof.
Discharged witnesses remain owned through the post-serialization `/proc` seal,
including unreaped zombies; an interrupted closing emits an incomplete summary.
Admission acquires every pending batch member's pidfd before metadata, discovery
or resource capture, so earlier capture work cannot erase a later member's native
first-sighting generation.
Every otherwise unproven uncaptured generation preserves the exact
`new live process not captured` selection veto. Response-closing coverage can
instead admit a new generation through the full ordinary capture and repeat the
fixed point; it cannot declare that generation absent. Neither comm, credentials,
quarantine mode nor metrics grant authority. All global fail-closed seals and
90s/120s bounds are unchanged.
This is equivalent to existing witnessed-departure discharge within
`managed-cooperative-v1`, not proof that every kernel reference has vanished.
Queued/in-flight SCM_RIGHTS, kernel-retained references after process exit and
fork-hopping across PID wraparound are residual risks under the same documented
model bounds; the ESRCH path does not add or waive those exclusions.

The candidate collection-view slot is an optimization owned by its selected
task, not a cross-task proof. An interrupted/departed predecessor retires only
slot eligibility: its registered graph and ledger contribution stay retained.
A different selected task captures its own native fs/mount view before matching
or mount coverage; explicit retained coverage still rejects task mismatch.
Native controls `departed_collection_owner_cannot_poison_next_selected_task`,
`interrupted_capture_retains_inventory_before_full_capture_and_late_task_closure`
and `actual_shared_descriptor_batches_keep_mount_views_and_positive_veto` cover
departure, interruption and real split-mount positive vetoes.
`actual_multiple_late_arrivals_seal_comm_and_preserve_selection_veto` covers
multiple native arrivals, seals a real late worker's generation and comm, and
preserves the selection veto; the focused metrics control also covers the
production log cap.
A fatal SIGALRM uses the default kernel disposition and does not unwind Rust
guards, so it cannot promise a Drop-emitted terminal summary. The fixed hard alarm
is armed before the cooperative deadline is constructed; cooperative checks also
cannot interrupt a blocking kernel operation. Missing terminal evidence is unknown,
never an empty or completed survey. No alarm/deadline or runtime policy is relaxed.
The ignored census test
`census::tests::actual_independent_owned_process_failures_aggregate_without_hiding_unvisited`
uses four owned kernel processes, records two independent generation failures,
proves one survivor and preserves the fourth as unvisited.

Non-leader departure may use an authenticated native `PIDFD_THREAD` terminal
witness. Linux deliberately delays a premature group leader's pidfd readiness
until its last sibling exits, so leader-only `pthread_exit` remains UNKNOWN;
stat Z is never a substitute for the native witness. Opening a thread pin is
bracketed by generation and both retained proc-directory identities; one physical
pin is shared between its retained contexts. Unsupported/denied thread pinning
retains the distinct original group/task-list fallback: only a missing nonleader
re-proven absent qualifies there. Whole-process departure still requires the
retained proc capability and whole-group pidfd death; an exited leader never
dismisses its live siblings. ENOENT/ESRCH alone, stale identities and opaque
failures remain protective.

Memory/files representative handoff selects only native-proven live enrolled
members and recloses every live native class member. Admission/departure retries
are bounded; an established live mismatch remains HOLD. Missing-FD repair uses
the same live files representative with full native class/selected-task seals,
retaining every old table, repair and positive pin. Actual non-leader exit,
comparison-boundary departure and missing-FD repair controls require survivor
closure and preserve the candidate-mapping veto.

A memory-class member's generation is its native-pinned PID/start time and
retained task/top-level proc-directory identities, not its PPID. Real reparenting
can change PPID while the task, pidfds and mm remain live. Native `KCMP_VM`
still authorizes class membership; all departure, mapping and positive-pin
proofs remain mandatory. Task/runtime ownership identities continue to include
parentage. The owned reparent regression preserves candidate mappings and
rejects reuse of the old ownership scope while admitting the same native mm
under a freshly authenticated task scope.

Distinct-mm lookup brackets its negative-only search with one opening and one
closing full target seal. An unequal native comparison merely rejects sharing
and grants no negative holder evidence, so it does not repeat target credential
and namespace reads for every rejected class. Positive admission retains its
fresh target seal, native `KCMP_VM`, representative liveness and complete class
closure. The native many-class control bounds target seals independently of
the number of rejected classes and rejects departure during admission.

Native object location and candidate results are memoized only within the
existing collection/closing proof phase. Every new closing or emission phase
clears the memo, so its first lookup performs the fresh native reopen; task,
FD-slot, mapping, mount/root and generation seals are unchanged. The key includes
the retained view, mount/device/inode, mode and current held-object spelling:
hard-link dentries and renamed objects must not share pathname membership.
A retained object pin prevents inode-ABA; positive vectors are Rc-shared while
empty results allocate nothing. Reference effects remain distinct. Ledger growth
or freeze invalidates cached outcomes, and a full memo performs the ordinary
fresh proof rather than admitting absence. Departed-process discharge is not
replaced by a new requirement to reopen its historical cached objects.
After exact store positives, backing classification and native-view enrollment,
a linked fixed regular FD/map/executable or FIFO needs no leaf pathname location
when its device excludes actual candidate and descendant-mount devices. A device
present only as a covering ancestor may use the existing nontraversing proof;
the complete dircap ledger is not weakened. The exact, listed, visible native
mount root is retained once per view/mount and freshly closed with the
appropriate ledger or ancestor-only proof. A candidate subtree bind-mounted
onto an ancestor still has the candidate device and remains protective. Missing
origins and covered mounts keep their existing HOLD/proxy requirements. Unlinked objects
and proxy/opaque filesystems retain their existing proofs; new graph contributions
and final frozen-ledger closure remain mandatory.

A namespace-negative directory shortcut additionally requires the complete native
kernel mount graph to contain **no device in the entire scope ledger**, not just
no candidate-root device. Its device inventory is derived once per pinned native
namespace identity from the existing `NamespaceCache` snapshot; no task-relative
`mountinfo` text or chroot-filtered table is used. The cached value is the positive
device set, never a negative boolean: every use intersects the current growing
ledger, and final closure repeats the frozen-ledger intersection. A linked
directory FD, cwd or root can skip its leaf pathname location only when its exact
held mount is listed and its visible native mount root is pinned in that task's
full-root view. The retained backing receives fresh native location and complete
namespace closure; task/root bindings, resource seals and independent dircap
qualification are unchanged. Missing origins, foreign/detached directory mounts,
covered roots and overlay/FUSE never gain an exclusion. A candidate bind anywhere
in that complete namespace vetoes this directory shortcut. Fixed regular objects
retain the narrower existing backing proof rather than acquiring a device-only
exemption; d392's inherited-third-namespace missing-origin HOLD is unchanged.

The ignored native control
`candidates::tests::actual_namespace_negative_keeps_bind_and_scm_rights_authority`
uses an x86_64 privileged Python keeper to pivot a receiver into a disjoint tmpfs
namespace, then actually passes both a candidate file and a foreign off-ledger
directory with a candidate descendant bind using `SCM_RIGHTS`. The candidate
stays positive/HOLD and the foreign directory stays UNKNOWN/HOLD through fresh
closing phases; a 64-file local cohort plus its directory skips expensive leaf
locations only with the retained namespace/ledger proof. A second receiver with
a candidate bind vetoes namespace-negative. This covers received capabilities,
not adversarial capabilities still queued in a socket: the managed-cooperative
lifetime boundary above is unchanged.

Native namespace-seal failures identify the pinned native namespace ID and the
failed inventory, ordering, count or record invariant. Changed records name only
the differing fields and native mount ID, never filesystem path contents.
Closure distinguishes an elapsed local deadline from a changed snapshot, while
native syscall errno/kind and every fail-closed check remain unchanged.

FD closure may replace reopening/requalifying an unchanged fixed native regular
file or FIFO with a current-slot metadata identity check when the candidate
matcher proves its device disjoint. Exact store positives and every retained
descendant-mount hazard precede this proof. Both FD-table membership observations
and task/class seals remain mandatory; changed/missing slots take the full repair
path, so closing an excluded FD and reusing its number for a candidate still
HOLDs. Directories, proxy filesystems and path-bearing kernel objects keep full
seals. This does not weaken whole-process closure.

Within one owning process resource pass, memory-class member generation/directory
seals may be memoized only after their native check, against that retained
PIDFD_THREAD/start-time enrollment and the pass epoch. Every use still polls both
thread and group pidfds; task credentials, namespaces and native class comparisons
remain fresh. Complete process closure suspends the memo; complete class closure
invalidates every member seal. A later pass, foreign inactive owner, or kernel
without PIDFD_THREAD repeats the full proc proof. Exited members cannot consume a
hot memo. No seal escapes its retained native witnesses or resource pass.


New live tasks are reconciled append-only. The cumulative ordinary allowance
remains three task passes; a separate cumulative allowance of sixteen covers
successful shared-only batches. Sharing changes **only round charging**, never
capture, class assignment, caches, authority or seals. Each new task still receives
actual task/mapping/namespace scopes and independent files-class proof; old
indices, pins, positive references and uncertainty are not discarded.
An exempt batch must add at least one task, with every new task proven through
live thread pidfds and native `KCMP_FILES`, `KCMP_FS` and `KCMP_VM` equality to
an earlier same-TGID task whose references were successfully retained. Both
identities, generations, UID quartets and namespace inodes are sealed before
and after comparison. Discovery has no eligible representative. Missing pins,
failed comparisons, departures, mixed batches, empty batches and errors charge
the ordinary allowance. Conservatively, even a previously witnessed retained
departure prevents exemption. Neither allowance resets between response rounds;
exhaustion remains UNKNOWN. Root-only numeric diagnostics report both counters.
Global coverage admits only newly observed native process generations until
the first empty pending set, under the original deadline and cumulative
task/object/reference budgets, not a fixed PID-batch count or simultaneous
quiet all-host PID list. Previously covered generations are not resource-
recaptured; old pins, positive references and uncertainty remain retained.
Reused generations or exhausted deadlines/budgets remain UNKNOWN. No
whole-request ENOENT restart discards the evidence graph.
Every known current TID is generation-sealed, including when its retained old
thread pidfd is already readable. Departure cannot discharge a replacement on
old pidfd readiness alone. Retained task and top-level proc-directory identities
also reject reuse within one start-time clock tick. Reuse is a sticky typed HOLD,
not a birth-admission retry or a dischargeable lifecycle error. The chosen-TID
control retains the old ready pidfd, reuses its number for a private FILES/FS
candidate holder, and requires HOLD. It writes `ns_last_pid` only inside an owned
single-UID user+PID namespace; both the harness and fixture reject the initial
namespace. Same-tick directory-identity input substitution is explicitly injected,
not a claim that the native reuse occurred in one tick.
The generation seal first resolves membership inside the retained TGID. Reuse
by an unrelated process therefore preserves the old departure; that new group's
candidate references remain subject to global admission. A second chosen-number
control requires exactly this separation. These two namespace-contained controls
pin actual FDs and cwd directly; they do not require initial-userns `map_files`
authority or claim a complete all-host resource census.

A typed lifecycle failure may defer exactly its retained process generation to
a later reconciliation. Only readiness of that generation's native process
pidfd and successful qualification of every retained capability discharge the
failure. The consumed departure cannot clear a later failure after numeric PID
reuse; new live generations still require admission. Permission, unsupported,
positive, untyped resource-instability and deadline failures stay sticky. Positive root
references and all retained pins remain intact; no missing-PID or dead-leader
shortcut grants absence.

The live `Census` owns the complete process/resource/witness and runtime graph
through emission. Its final response seal recloses generation, resources,
namespace/classes, mounts, candidates and global membership after EACH
serialization, including any fixed-point response rebuilt after full admission.
Typed task births discovered during response closure use the same full pending-task
admission as ordinary census closure, followed by a full census recheck and another
serialization/final-seal attempt. Existing native FILES/VM classes may share physical
captures, but every actual task's root/cwd/executable and native view are proved;
TGID or shared credentials never substitute for capture. Original cumulative
task/object/reference limits, the ordinary three-pass allowance, retained histories
and original deadline remain in force, alongside the separate sixteen-pass
shared-only cap. Owned native controls exercise five shared birth batches with
growing task/object charges and retained resources; separate FILES/FS unshares,
candidate holders, mixed/departing batches, representative departure, empty/no-proof
batches, a candidate opened after classification, and both hard caps. Separate
execs exercise distinct TGID/mm rejection. KCMP failure and missing-pidfd/UID/
namespace/TGID boundary negatives are explicitly injected classifier inputs,
not claims of native kernel errors or credential/namespace changes.
Late tasks may conservatively receive separate files classes; controls assert
their actual retained resources, not class cardinality. The private holder
retains a candidate directory FD and enters it in its private FS context, so its
expected `InUse` evidence is distinct from a regular file FD's `RetainedBytes`.
Owned-kernel regressions cover exit during discovery, retained witnesses after
reap, a dead leader with a surviving sibling, and newly born private holders.
The hidden-overlay-lower regression also requires HOLD after a lower bind is
detached: current path `st_dev` cannot identify the backing still retained by
overlay. These ignored root fixtures are not run by ordinary library builds.

Each task pins both `/proc/<tgid>/task/<tid>` and top-level `/proc/<tid>`,
authenticating both generations during closure. Root/cwd/exe/fd/namespaces use
the nested task scope; mappings use only top-level `map_files`. Linux's nested
task proc table does not expose `task/<tid>/map_files`; ENOENT there is not
empty mappings or departure evidence. The ignored
`tests::actual_departed_thread_churn_preserves_survivor_fd` regression exercises
real task births/exits, a surviving unshared FD table and file-backed mapping,
newcomer veto, live FD disappearance and failed leader-generation proof.
These source-only changes do not activate a collector or add a diagnostic mode.

The EROFS classification does not exempt mount membership: an EROFS-held candidate
file remains a current reference. Unit classification is not a substitute for
separate real mounted-file VM qualification or permission to activate a collector.

The builder runs the real Rust unit runner against the reused lower libraries.
The isolated bind/detached-mount fixture additionally requires an isolated mount
namespace with `CAP_SYS_ADMIN`; a skipped privileged fixture is not live census
qualification. Library or codec success never authorizes deletion.

The proc library additionally exports inactive Linux 6.18 mount-query primitives:
`linux::{mount_namespace_id, mount_namespace_info, list_mount_page, stat_mount,
MountNamespaceInfo, MountBuffer, REQUIRED_MOUNT_FIELDS}`. The syscall boundary is
extracted from reviewed snapshot `93eaf04e0115d3390f70ebd9aec2baaf2c5e6218`.
Both queries take a retained namespace `File`; list/stat use the dedicated FD
selector in the 32-byte `mnt_id_req`, with numeric namespace ID zero, never a
current-namespace fallback. Pages hold at most 256 IDs; statmount returns only
the declared 512..=16384-byte record from an aligned, initialized reusable buffer.
The requested field mask is `0x7b`; interpreting fields, strings and namespace
binding remains the consumer's responsibility. Static assertions cover ABI
sizes, field offsets and output alignment; unit regressions cover strict record
lengths and FD-only request construction without privileged mount queries.
These std-only exports do not change `NativeView`, privileges, capabilities or
namespace membership, and do not activate a consumer. Kernel/permission errors
remain errors, never evidence of absence. Production qualification still requires
the real Linux 6.18 privileged VM path, including whole-namespace visibility from
a confined caller without `CAP_SYS_ADMIN`; primitive unit success is not that proof.

An opening-unlinked native directory mount root may discharge **only its own
root-subtree exposure**. The kernel `//deleted` encoding is opaque metadata,
not a former path and not deletion authority: it also appears on live,
nonempty unhashed dentries. Authority requires an actual pinned directory with
link count zero, matching **unique** statx/statmount mount identity, and stable
device/inode, type, filesystem and zero link count through closure. This rule
admits only ext4 and tmpfs, requiring both superblock magic and the exact sealed
mount kind; ext2/ext3/devtmpfs magic aliases do not qualify. Ext4 additionally
requires a supported native statx encrypted-attribute field with its encrypted
bit clear. Linux6.18 tmpfs has no
fscrypt inode support. Xfs, ramfs, btrfs, ZFS, EROFS and all other filesystems
remain HOLD for this rule; the filesystem/attribute matrix is policy coverage,
not native evidence for those excluded filesystems.
An unlinked file root does not receive this directory proof.

Parent, mountpoint, descendant and stacked-mount records remain in the complete
namespace graph. The rule never supplies a filesystem coordinate, never
discharges ordinary FD/cwd/root/`..` capability matching, and never clears an
earlier positive. In particular a linked-to-unlinked transition still changes
the sealed record and holds the global closure. Pure encoding/policy tests do
not substitute for the isolated native exclusion controls.

## Privileged holder server (inactive)

`shared/worktree-holder-evidence-server.nix` accepts `pkgs`, `allowedRoots`,
non-root `ownerUid`, and optional `managedPolicy` (default `null`, fail closed).
It builds the actual privileged server and Rust unit runner, but installs no
socket/service, unprivileged client adapter, or consumer binding. Its executable
defaults to only `--serve-once`; every other mode or additional argument fails closed.
An inherited authenticated fixed-endpoint socket is required for a live request.

The server links the protocol/digest, proc, and mounted-membership libraries.
The mounted constructor receives the exact same `allowedRoots` as the server
policy digest. Ordinary process/task generations, credentials, namespaces,
resource pins, and closure rechecks belong to the proc library; root membership,
original collector EX-FLOCK authentication, mounted-source vetoes, and managed
runtime policy remain in the server assembly. The sole source-authenticated
bootstrap role still classifies its actual root/cwd/exe/stdio and mappings.

A non-null managed policy must explicitly provide
`daemon = { launcher = "/nix/store/..."; executable = "/nix/store/..."; }`.
The policy digest includes both immutable paths. Systemd ExecStart must name
the declared launcher, while the actual held daemon executable must match the
separately declared executable inode and mount. This supports a Nix ELF wrapper
without treating arbitrary systemd metadata or the observed executable as
enrollment. Both root-owned, non-writable native executable paths are retained
and rechecked through closure; all daemon namespace, cgroup, listener and
peer-credential checks remain mandatory. A mismatched pair yields incomplete
UNKNOWN, never negative holder evidence.
The real ELF-wrapper/mismatched-pair regression requires isolated Linux root
and native immutable-store ownership. Ordinary builds export but do not run
this ignored test; privileged native qualification must exercise it.

`HOLDER_EVIDENCE_PRODUCER_ID` is the final executable package's output placeholder,
not any linked library's identity. Peer executable authentication remains bound
to that same output's `bin/worktree-holder-evidence`. A later combined client
package must compile both roles in that final package environment; this
server-only artifact does not authenticate an independently packaged client.
The package exports neither `holderEvidenceClient` nor `processEvidenceCommand`.

## Same-binary holder clients (inactive)

`shared/worktree-holder-evidence.nix` uses the same policy parameters and compiles
the server and its strict clients into one immutable executable. The standalone
server constructor remains server-only by default; the client constructor enables
the client source at compile time, not through an environment or runtime override.
No socket, service, scheduled cleanup or deletion is installed by either package.

`--client-v2` accepts strict worktree JSON and returns validated fresh v2 evidence.
`--pnpm-client-v2 --pnpm-store-evidence-v2 ...` preserves the fixed seven-field
store contract. Both authenticate the fixed root-owned socket, same-host boot,
actual root peer, complete requested scope and suspend-inclusive proof expiry.
The server independently authenticates the real parent collector and its original
root/exclusive-maintenance-lease open-file descriptions for store observations.
The client creates no artificial cwd reference to the candidate.

Only wire version 2 and the `/v2/holders` route are accepted: capture duration is
at most 90,000,000,000 ns and expiry is exactly capture-start + 120,000,000,000 ns.
The server's fatal alarm and one original cooperative deadline are 90 seconds;
the same-binary client has a 110-second invocation bound and the store collector
has 115 seconds, both within the 120-second proof lifetime. No per-read deadline
reset or concurrent census is introduced; RootSelfRole retains its one-task
bootstrap and every closing seal uses the original deadline.
The unchanged `managed-cooperative-v1` model describes authority, not wire format.
The v2 producer is a new immutable package output; endpoint/unit names need not
change because nonce, producer and atomic binding reject old frames. Old evidence
is disposable, expired, nonce/producer-bound live proof regenerated from `/proc`;
Johannes approved omitting a v1 reader arm. Histories/intents are untouched.
Rollback uses the already-built v1 artifact and operator unit backup, not legacy
source paths or a dual reader. This source change activates no service or cleanup.


The final package exports `holderEvidenceClient = { path; producerId; policyId; }`
and `processEvidenceCommand`, a fixed wrapper for that **same executable**. Its
producer ID is the final output directory, not a separately compiled client or
library. Generic worktree callers must veto every current reference, including
retained-byte records; only the immutable-store adapter may accept complete
byte-only evidence, and existing native store positives remain vetoes.

`tests/pnpm-store-gc-holder-vm.py` is a controlled joint-VM fixture for UID1000
without capabilities, using actual bound and portable production collectors.
It requires opaque regular-file byte evidence to pass only through the fixed
adapter, opaque cwd references to veto, real shared/exclusive lease exclusion,
and immediate apply to preserve the original observation and payload during the
24-hour floor. It never edits clocks or observations or enables a test collector.

Every build reuses the protocol library's unconditional actual-codec fixture
comparison, then compiles/runs the real server/client unit runner. Deployment
additionally requires the single final integrated security review, actual root
service and confined-caller/whole-host qualification, and governed policy rollout.
## Observability

Aggregate tasks replace (never prepend to) `PATH` with nixpkgs Watchman's bin
directory by default. To use a signed host Watchman on macOS, explicitly declare
the executable in the ignored `devenv.local.nix`:

```nix
{
  effectUtils.buck2.watchmanBin = "/usr/local/bin/watchman";
}
```

The override must be absolute. A task-local `watchman` launcher executes that
exact binary without copying or modifying it. Buck2's Watchman client discovers
the CLI as `watchman` through `PATH`; it does not support a
`BUCK2_WATCHMAN_BIN`/`WATCHMAN_BINARY` selector. There is no ambient PATH probing.
Restart an existing Buck2 daemon (`buck2 kill`) after changing the selection;
an already-running Watchman server retains its original executable/permissions.

The pinned Buck entrypoint keeps Watchman socket, state, PID and log files in
`/tmp/eu-wm-<uid>-<home-hash>`, a current-user-owned 0700 directory. The hash is
the first 12 SHA-256 hex characters of the resolved HOME. The socket is `sock`
inside that directory (at most 39 bytes for a 32-bit UID), independent of HOME
depth. One HOME reuses one persistent service across commands/worktrees; different
job HOMEs remain isolated so one runner job's process cleanup cannot stop another
job's service. No per-invocation directories are allocated or services stopped.
The launcher exports `WATCHMAN_SOCK` for native Buck and passes the same socket
explicitly to admission's Watchman CLI, along with the managed state/PID/log paths.
An explicit `WATCHMAN_SOCK` remains caller-owned: hosts with their own managed
Watchman service may set it to that service's socket. Admission connects without
spawning or managing the host service. Oversized sockets or unsafe managed
directories fail closed with an actionable socket admission error; there is no
fallback to Watchman's potentially oversized HOME-derived path.

A niced gate may connect to a running managed service, but never spawn one.
Leftover `sock` or `pid` files do not establish that the service is running.
If the managed service has died, run the exact managed start command printed by
the priority admission error once **outside the gate, un-niced**, then rerun the
gate. That command selects the same socket/state/PID/log paths; Watchman acquires
its pidfile lock and replaces the stale socket itself. Do not manually delete
the socket or PID file or relax the shared service priority limit.

Standalone Watchman CLI queries and watch cleanup must also pass `--sockname`;
the CLI does not honor `WATCHMAN_SOCK` as native Buck does. The consumer-root and
file-watcher contract fixtures resolve the production location through
`prepareWatchmanEnvironment` and select it explicitly, including during cleanup.

Import the sibling observability module once to capture native devenv spans
and effect-utils task spans as one otelite trace:

```nix
imports = [
  (inputs.effect-utils.devenvModules.observability {
    project = "my-repo";
    # Optional: compose the full Collector/Tempo/Grafana stack.
    backend = "auto";
    # Optional: gate an existing aggregate task on the hermetic shape check.
    wireInto = [ "check:all" ];
  })
];
```

The default `backend = "ambient"` adds only `otel-span`, otelite, and the
`otel:profile:setup` / `otel:verify:setup` tasks. Task wrappers resolve the
module-owned bridge through `OTEL_SPAN_BIN`, so nested devenv task environments
do not depend on ambient `PATH`; capture tasks also prefer otelite's
invocation-scoped HTTP endpoint over a repository's ambient collector endpoint.
The module intentionally avoids the full local observability stack. Override
`profile` to capture a different task graph, or set `profile = null` when only
the packages and project attribution are needed. Use `profile.prerequisiteTasks`
for outer tasks that must complete before the nested devenv process can evaluate.

### Characteristics:

- **Configurable** via function parameters
- **No repo-specific assumptions** (paths, package names, etc.)
- **Exported** in `flake.nix` under `devenvModules.tasks`
- **Documented** with clear usage examples

### Available Modules:

- `check.nix` - Aggregate check tasks (check:quick, check:all, configurable strict typecheck gate)
  The repository's pre-commit entry launches the entire task graph through
  `scripts/without-git-local-env.sh`. It removes the variables reported by
  `git rev-parse --local-env-vars` before starting devenv, so fixture Git
  commands resolve their own repositories instead of the caller's staged index.
  This affects only the child task process, not the committing Git process.
  `git-hooks:environment:test` checks this boundary using disposable repositories
  and a staged sentinel index; it is part of `check:quick`.
- `devenv-eval-input-budget.nix` - Per-attribute recursive eval-cache input budget,
  wired into `check:quick` and `check:all` by default
- `clean.nix` - Clean tasks
- `worktree-teardown.nix` - Thin `worktree:teardown` wrapper, inherited by setup,
  check, clean, and worktree-guard imports. For removal, use the installed
  `worktree-teardown <worktree-path>` command from the effect-utils flake's
  `worktree-teardown` package, not the retiring checkout's devenv shell.
  Its runtime includes the repo-pinned Buck2 client (the same package used for
  `BUCK2_BIN`) on platforms listed in `nix/buck2-release.nix`; other platforms
  retain ambient Buck2 lookup. Git, coreutils, findutils, awk and jq are always
  included. The flake's `worktree-teardown-runtime` check exercises native offline
  daemon cleanup on supported platforms and editor-free teardown elsewhere,
  with an otherwise empty PATH. Watchman remains optional; `devenv` is supplied by
  the caller only for explicit editor-release opt-in, and Bun appears only in
  the repair diagnostic, not in teardown execution.
  It accepts one absolute/relative path from any cwd, executes no checkout code
  by default. Exit 0 means completed; 2 is invalid usage; 3 means an owned
  `.editor-view` or lease-only root is present without release opt-in: rerun with
  `WORKTREE_TEARDOWN_EDITOR_RELEASE=1`. Exit 3 occurs before any mutation.
  Other nonzero statuses are failures, including propagated command statuses.
  It stops every root-owned Buck isolation and releases reachable Watchman and
  root-keyed admission state. Editor-free checkouts report release skipped unless
  `WORKTREE_TEARDOWN_EDITOR_RELEASE=1` explicitly permits the checkout's task;
  Nix builds/substitutions are disabled even then. The warm-shell devenv wrapper
  opts in when `buck2:editor:release` is defined, with final retirement enabled.
  The command makes real
  directories owner-writable using NUL-delimited find scans and a sorted streaming
  ownership-prefix filter before batched chmod. It never follows symlinks or
  chmods nested Git/megarepo ownership boundaries. Both scans prune unreadable
  directories; owned unreadable roots still receive owner-write permission.
  Never auto-scheduled; indirect Nix gcroots are left to become dangling and be
  pruned by Nix GC.
  Bypassing this refusal with plain `git worktree remove` can unlink
  checkout-local snapshots while leaving host-shared content-store blobs. These are
  not Nix GC objects: `collect-content --content-store <store>` or subsequent
  publisher/release maintenance collects validated blobs once their link count
  is one. See [editor-root removal](../../../packages/@overeng/buck2-tools/README.md#retired-worktree-removal).
  Its live shell fixture also runs through `devenv-modules:test`; the repository's
  aggregate runner supplies pinned fingerprint, copy, move, and JSON tools rather
  than relying on a developer's ambient tool-input environment. The fixture uses
  ordinary glob expansion compatible with the runner's `bashNonInteractive`,
  which omits shell-completion builtins.
- `genie.nix` - Genie config generation tasks
- `lint-oxc.nix` - Linting tasks (oxlint, oxfmt)
  - `lintPaths` are Git pathspecs. The lint tasks enumerate tracked and untracked
    non-ignored files through `git ls-files` before calling oxlint/oxfmt, and do
    not use devenv's `execIfModified` glob walker.
  - `lint:check:no-tailwind` runs within `lint:check` (and `check:quick`) by
    default. It scans tracked and non-ignored untracked package manifests,
    JS/TS imports, Tailwind config filenames, and CSS/Astro/Svelte/Vue style
    directives. Each violation includes a file, line, and StyleX remedy.
  - Approved exceptions live in a consumer-owned `.no-tailwind-exceptions.json`
    containing an array of `{ "path": "examples/**", "reason": "Standalone example apps" }`.
    The file is optional, so existing consumers can declare exceptions before
    repinning effect-utils; the older lint module does not need to parse them.
    Paths are anchored; `packages/@local/**/example/**` covers nested example
    apps, while `"**"` explicitly exempts an entire repository. A reason is
    required; other library paths remain guarded.
- `megarepo.nix` - Megarepo workspace tasks
  - `effectUtils.megarepo.setup.mode` is a typed `"tracking" | "locked"` option,
    defaulting to `"tracking"` to preserve local development. Set it to
    `"locked"` in consumer configuration for reproducible setup, or opt in per
    invocation with `MR_SETUP_MODE=locked devenv tasks run check:quick` (likewise
    `check:all`). The process-level override reaches setup dependencies;
    setting environment only on the aggregate check task does not. `CI=true`
    always selects locked commits, even if the override requests tracking.
    Locked setup materializes `megarepo.lock` commits without fetching refs or
    rewriting locks. Canonical non-CI runners must explicitly select locked mode;
    invoking a task named `check:*` alone does not change the setup policy.
    Status validates the effective mode before checking readiness. Successful
    setup records its mode under `.devenv/task-cache/mr-apply/setup-mode`;
    switching between tracking and locked invalidates readiness, including
    outer setup cache hits, so apply materializes the requested worktree policy.
    Every shared apply path (`mr:setup`, `mr:bootstrap`, `mr:apply`, and
    `mr:fetch-apply`) removes that proof before mutating member mounts, so an
    explicit remount or failed apply cannot leave stale setup readiness.
  - `(taskModules.megarepo { setupCommitMembers = [ "livestore" ]; })` additionally
    prepares those members' nested megarepo trees in fresh commit worktrees.
    Local readiness checks every non-skipped root member with `mr status`
    (without `--all`), then runs `mr status --all` inside only the listed,
    non-skipped members that have their own megarepo config. Unlisted nested
    trees do not block readiness; ordinary listed repos need no nested check.
    These exact-lock checks also run on the outer setup cache-hit path.
    Default `[ ]` prepares and checks root members only.
    With `CI=true`, a non-empty list passes `mr apply --commit-all-members`,
    preparing every root member's nested tree to match the root-level
    `mr status --all` readiness check.
  - Setup probes `mr apply --help` before using `--verify-shared`, keeping
    older published products usable without passing an unsupported flag.
    Failed probes stop setup; legacy canonical-mutation refusal remains
    fail-closed. The probe never changes the selected setup mode.
  - Shared `genie:prepare` waits for `mr:setup` when that task exists, so Genie
    run/check/watch and `lint:check:genie` in both lint modules await member
    sources before their status or execution scripts. Concrete Buck task
    dependencies remain consumer-owned; shared `buck2.nix` exposes execution
    helpers rather than defining a generic typecheck task.
  - `megarepo-product-flags.test.sh` evaluates these task scripts with optional
    member preparation enabled and checks every emitted command/flag against
    the manifest-backed Nix `megarepo` product's help. The `pr/quality` gate runs
    this contract on pull requests and rejects task/source changes that outrun
    the published CLI; source CLI tests alone cannot prove the consumer contract.
    Extraction must find flags and include CI nested setup's
    `mr apply --commit-all-members`, so empty/partial extraction fails closed.
    Product refreshes come from the protected-main `publish-products` job in
    `ci.yml` (push or `workflow_dispatch`), which proposes
    `automation/buck2-products-manifest`. Land its manifest PR before consumers
    repin task modules requiring new flags; never hand-edit product provenance.
- `flake-lock-duplicates.nix` - Exact duplicate flake lock-node policy
  - `(taskModules.flake-lock-duplicates { lockfiles = [ "flake.lock" ... ]; })`
    selects the lockfiles and only defines `nix:flake-lock:check-duplicates`.
    Each consumer explicitly attaches that task to its authoritative aggregate
    gate.
  - Lockfile paths are resolved relative to the task working directory.
  - Each lockfile is checked independently. Complete `.locked` identities are
    never compared across files. The task reports every within-file duplicate
    group in deterministic order and fails for missing or invalid lockfiles;
    similar but non-identical identities are allowed.
  - The root flake shares `tsgo`'s unstable Nixpkgs input with its canonical
    `nixpkgs`. The standalone browser flake exposes `flake-utils` and forwards
    it to `playwright-web-flake`. Consumers importing both flakes should share
    that identity through a one-level override:

    ```yaml
    inputs:
      effect-utils:
        url: github:overengineeringstudio/effect-utils/published
      playwright:
        url: github:overengineeringstudio/effect-utils/published?dir=nix/playwright-flake
        inputs:
          nixpkgs:
            follows: effect-utils/nixpkgs
          flake-utils:
            follows: effect-utils/flake-utils
    ```
- `nix-cli.nix` - Nix CLI build/check tasks
- `pnpm.nix` - pnpm install tasks
  - `lockfileMode = "frozen-in-ci";` allows local lockfile edits while passing
    `--frozen-lockfile` whenever `CI` is non-empty at runtime (including `CI=0`).
    With `CI` unset or empty it passes `--no-frozen-lockfile`.
    `"frozen"` always freezes installs; `"unfrozen"` never freezes installs.
    The legacy `frozenInCi` option defaults to `true` and, despite its name,
    maps to `"frozen"` everywhere; `false` maps to `"unfrozen"` everywhere.
    Omit `frozenInCi` when setting a non-null `lockfileMode`; combining them
    is an evaluation error. Update/dedupe remain explicit lockfile-authoring
    tasks, independent of the install lockfile mode.
  - Local development shares one complete pnpm Store Cache between trusted
    roots of the same OS user. `GITHUB_ACTIONS=true` or the explicit opt-in
    `PNPM_JOB_LOCAL_STORE=1` selects the job-local Store Cache under
    `<root>/.devenv/pnpm-store-pure-v1` (with a workspace suffix for nested roots).
    `CI=1` alone keeps shared storage, so non-watch dev-host tasks reuse the cache.
  - By default dependency graphs and `node_modules/.pnpm` remain
    Materialization-Root-owned. Pass `globalVirtualStore = true;` to opt local
    development into pnpm's graph-hashed shared projections with the isolated
    linker. Genie authors `enableGlobalVirtualStore: true` in workspace YAML.
    Hoisted linking does not use GVS.
  - GVS uses `PNPM_CONFIG_ENABLE_GLOBAL_VIRTUAL_STORE=true`, not the ineffective
    pnpm 12 kebab-case `--config` spelling, and leaves `virtual-store-dir` unset.
    Both modes use the complete shared store declared by
    `pnpm-install-contract.json` (`~/.local/share/pnpm/store-shared-v1`).
    `PNPM_SHARED_STORE_DIR` overrides the local shared store in either mode.
  - Job-local mode explicitly disables GVS (including inherited environment/YAML
    opt-ins) and uses the job-local store and projection. Other CI runners must
    set `PNPM_JOB_LOCAL_STORE=1` to obtain that isolation. Fixed-output preparation
    stays root-local and GVS-disabled.
  - Effective `frozenStore: true` policy also disables GVS, but retains the shared
    CAS selected above. The selector reads `pnpm config get frozen-store` using
    one absolute native binary resolved by the CLI guard's shared dispatcher:
    explicit `pnpmPkg`, otherwise the first non-guard pnpm on PATH.
    That path is selected once per storage prologue and used for policy reads,
    installation, and stale-projection repair, with the caller's isolated
    `XDG_CONFIG_HOME`. Shell entry needs no task guard passthrough.
    Both storage selection and stale-projection repair include configuration
    overrides from `installFlags` in that query. An explicit writable override
    (`--frozen-store=false` or `--no-frozen-store`) therefore retains GVS even
    under globally frozen policy.
    Builds run in writable `node_modules/.pnpm`, not the read-only shared
    `links/` graph. This overrides workspace GVS without relaxing offline,
    frozen-lockfile, or frozen-store policy. Only these read-only installs lose
    cross-root graph reuse; normal writable installs still use GVS.
    Stale projections are still purged, but rematerialization omits `--force`,
    which pnpm rejects with a frozen store.
  - Install, update, dedupe, status, doctor, and shell setup share the selected
    policy. Readiness receipts include effective GVS/store policy. Health and
    projection fingerprints visit only this root's reachable shared instances,
    not unrelated graphs. Repair removes only root-owned links, never shared
    graph instances. Stores are writable state for trusted same-user consumers;
    verify tools that depend on package realpaths or implicit dependencies
    before opting in.
  - `pnpm:doctor` validates current install, storage and complete declared projection
    receipts (including executable wrappers). Its version-1 JSON includes exact
    install/projection hashes and resolved tools. Set `PNPM_DOCTOR_OUTPUT_FILE` to
    an absent caller-owned path for an exclusive mode-0600 machine report; consumers
    must read it only after successful task completion, not parse runner logs.
    Doctor and install must use the same evaluated module options, including
    post-install projection hooks; a different configuration is not healthy evidence.
  - Managed installs use pnpm's `auto` import policy and reject cross-device
    Linux storage before materialization.
  - `pnpm:store:migrate-legacy` explicitly replaces only the recognized
    historical `v11/files` bridge under the exclusive cache lease; normal
    installs and unknown bridges fail closed.
  - `PNPM_RETIRE_STORE_DIR=/path/to/legacy-store devenv tasks run pnpm:store:retire`
    reports a legacy host store's eligibility and unique-file byte size without
    deleting it. Set `PNPM_RETIRE_APPLY=1` to explicitly apply; the packaged CLI
    also accepts `pnpm-store-retire /path/to/legacy-store --apply`.
    The contract default and configured shared store are protected. Retirement
    enumerates current-repository git worktrees and, when `mr` is available,
    every worktree registered by repositories in `mr store ls --output json`.
    Root and nested workspace `node_modules` symlinks and CAS hardlinks refuse
    retirement, as do unidentified external hardlinks or incomplete proofs.
    The exclusive existing cache lease covers proof and deletion; apply renames
    to a sibling tombstone before deleting, leaving interrupted work retired.
    See [the host retirement contract](../../../context/dependency-materialization/04-store-authority/spec.md#legacy-host-store-retirement)
    for enumeration boundaries and failure behavior.
  - `pnpm-store-gc --git-dir /path/to/repo/.bare --root /path/to/worktree`
    reports historical root-local store retirement in a read-only dry-run.
    The collector supports Linux x86/x86_64 and ARM/aarch64, selecting each
    architecture's directory and no-follow open flags. Other Linux architectures
    fail at compile time rather than assuming compatible flags.
    On other platforms it exits nonzero before
    filesystem input access with `pnpm-store-gc: unsupported platform (Linux only; Darwin census not implemented)`.
    Repeat `--root` for explicitly selected worktrees; there is no fleet traversal.
    It never targets `$HOME/.local/share/pnpm` or `PNPM_SHARED_STORE_DIR`.
    Before ownership admission or lease creation, resolved paths and inode
    identities reject candidates overlapping either default shared store or
    `PNPM_SHARED_STORE_DIR`. Mount inventory also rejects mount points at the
    candidate root or below it, including same-filesystem bind mounts.
    Directory mount IDs define traversal containment; `st_dev` remains part of
    inode accounting only. Overlayfs payloads can expose differing backing
    device IDs without crossing a mount, so device-number inequality is not
    grounds to reject an otherwise contained historical cache.
    `--observe` records eligible roots without deleting payloads; after 24 hours,
    repeat the dry-run, then opt in to `--apply` to retire eligible payloads.
    An initial `--apply` only establishes the observation, never skips grace.
  - Eligibility requires the root to be absent from Git's worktree registry
    **and** have no `.git` marker, or its own checkout to have stopped owning
    the historical store. For effect-utils this is proved by HEAD containing
    `727cb7544bea32ec031c9f6e5e840cbe717e772a` (#1794). Consumer checkouts can
    prove resolved selection through matching `pnpm-storage-state` receipts
    and `.modules.yaml` metadata naming the default shared store (or the
    operator's `PNPM_SHARED_STORE_DIR`). Any projection still naming a
    worktree-local store protects the cache. Unknown metadata, incomplete
    ownership evidence, and Git worktree locks fail closed; PR closure alone
    does not prove a checkout stopped referencing its store.
  - The collector requires no own-UID cwd/open-fd references under the
    historical **store**, not the entire checkout, using Linux `/proc`.
    Besides component-aware path matching, references are pinned with `O_PATH`
    and compared against the candidate's complete device/inode inventory, so
    native bind aliases and hardlinked payload references also protect it.
    Negative identity evidence requires an observable native mount
    (`ext2/3/4`, XFS, Btrfs, ZFS, tmpfs or ramfs) for both the candidate and
    each regular-file/directory reference. Overlay, FUSE, remote/proxy views,
    detached/unobservable mounts and incomplete mount evidence fail closed:
    different device/inode numbers do not prove unrelated backing objects.
    By default this does not qualify unreadable container processes or authorize
    namespace-path translation. The package optionally accepts a
    `processEvidenceCommand` derivation, compiled to its fixed Nix-store executable;
    no environment, PATH or CLI override selects privileged evidence. It is not
    configured by the normal pnpm module. Only incomplete process evidence can
    request a fresh proof while holding the exclusive maintenance lease; a
    positive native process reference always vetoes collection. Candidate native
    mount, ownership, shared-store exclusions and identity checks still apply.
    The helper must independently pin and validate the actual client's candidate
    and lease FDs, identity/start time, complete process census, current namespace,
    backing origins, complete mount graph and declared host IPC scope. The
    authenticated root helper must establish genuine host authority. The
    consumer's full-identity uid-map check only rejects rootless mappings; it
    does not prove the initial user namespace, since a privileged parent can
    create a nested full-identity-mapped namespace. Rootless UID0 is not host
    authority. A live helper invocation is not a periodic file.
    The fixed command receives `--pnpm-store-evidence-v2`, candidate path,
    decimal device/inode, root/lease FD numbers, random 32-hex nonce and decimal
    client start time. Its only stdout is one newline-terminated tab-separated
    record: `pnpm-store-evidence-v2`, nonce, device, inode, `absent`, 64-lowercase-hex
    manifest digest, start time. Nonzero exit, mismatches, malformed records,
    stdout over 256 bytes, stderr over 4096 bytes or a 115-second invocation
    deadline fail closed. Before launch the unsafe-free consumer reads Linux's
    suspend-inclusive boot clock through `/proc/uptime`, conservatively charging
    its full centisecond truncation uncertainty. Evidence expires no later than
    that start plus 120 seconds, including queued output and successful exits after
    collector suspend/descheduling.
    It rechecks freshness after strict record validation; the lease cannot extend
    proof lifetime. Both output pipes are drained concurrently. No production
    helper is supplied or enabled here; deployment requires independent security
    review and actual namespace/IPC qualification.
    This is a cooperative accidental-breakage contract: direct directory
    capabilities and declared host IPC paths must be qualified, including the
    absence of host-shared sockets to store-touching services. Safety concerns
    future path reachability. Retained regular-file FDs and mmaps survive unlink
    and defer reclaimed bytes rather than invalidating existing holders.
    Adversarial queued directory-FD smuggling is outside this contract; mere
    absence of a candidate mount does not prove absence of directory capabilities.
    The isolated bind-alias test closes inherited non-stdio gate/Nix
    descriptors before its namespace exec: cloned mount IDs cannot attest
    descriptors retained from the parent mount namespace. Production keeps
    that unobservable-reference veto unchanged.
    Other-UID processes are outside the normal
    user-owned-cache flow; the CLI states this assumption explicitly. Unreadable
    own-UID processes fail closed, except the explicit Linux privileged-broker
    allowlist. SSH brokers (`sshd-session`, Tailscale SSH's
    `.tailscaled-wrapped` executable or truncated `.tailscaled-wra` comm)
    require a root-owned fd directory. The `systemd` user-manager exception
    requires `PPid=1` and nonzero permitted capabilities. Its `(sd-pam)` child
    shares the same exception only when its PPid identifies that same approved,
    same-UID manager. Only `ESRCH` or disappearance of the PID directory proves
    a process gone. A live PID with missing leader cwd/fd evidence requires
    inventory of its remaining tasks; unreadable task evidence fails closed.
    Other unreadable process classes fail closed. Every exception prints the PID,
    comm, executable
    (or its read error), parent, permitted capabilities, and the normal-flow
    assumption that privileged brokers do not use pnpm stores. The invoking UID
    must own the store; no privileged observer or GitHub/API access is needed.
    It rechecks checkout ownership, process references, and every payload inode's
    size/link-count/mtime/ctime under a proved exclusive Store Cache lease before
    retirement. Changed observed eligibility resets the 24-hour grace.
    The candidate is opened once at admission: its directory descriptor and
    inode/mount identity remain held through lease acquisition, proofs, and
    retirement. The lease is opened relative to that descriptor, and its locked
    open-file description remains held in the same collector process. Pathname
    replacement aborts rather than admitting a replacement directory; deletion
    never reopens the root path and verifies its identity again at the end.
    Linux retirement walks held directory descriptors with `O_NOFOLLOW` and
    compares each opened directory's mount ID before descending or unlinking;
    a newly inserted mount or replacement symlink cannot redirect the walk.
    Observations live in `$XDG_STATE_HOME/effect-utils/pnpm-store-gc` (default
    `$HOME/.local/state/...`); the stable store directory and maintenance-lock
    inode remain, so cooperating pnpm mutations cannot bypass the lease.
  - Output lists `would-free`, `grace`, `protected`, or `absent` per root and a
    `would-free-total` in bytes. Reclaim estimates count allocated blocks once
    per inode and exclude payload inodes still hardlinked outside the selected
    store; `allocated=` also reports the gross store footprint. These are not
    physical reclaim guarantees on compressed, snapshotted, or clone-sharing
    filesystems. Unmanaged processes can start after a census: stop/unpin root
    users first; process evidence does not replace lifecycle ownership.
  - Historical attribution: `8c5bc8e6be49440f03b9b0bb9504264352d47bd8`
    (#692) introduced the `pure-v1` namespace for lifecycle-free, integrity-
    checked frozen installs, not because Buck/Nix required worktree-local CAS.
    `4514099e0` (#922) selected a complete shared Store Cache with root-owned
    topology. `727cb7544bea32ec031c9f6e5e840cbe717e772a` (#1794) stopped
    treating ambient `CI=1` as job isolation; ordinary dev-host tasks now share
    the cache even in non-watch CI mode. Copies created before that selection
    change can be historical, but age alone does not authorize their retirement.
  - Frozen installs and `pnpm:update` both use the current guarded pnpm
    runtime: pnpm 12 is outside the 11.5.2-11.14.0 `hasBin` window that
    required a separate lock mutator, so the dedicated pin is retired while
    `pnpmLockMutatorPkg` remains available for a future divergence. Root
    updates generate projections with validation deferred, repair the lock,
    then require `genie --check`; retained package records are rejected
    transactionally if they lose `hasBin` metadata.
- `setup.nix` - Setup tasks
  - `skipNonInteractive = true` keeps automatic shell entry cheap for
    non-interactive callers; `DEVENV_FORCE_SETUP=1` explicitly overrides it.
- `test.nix` - Test tasks
  - A package's `installTask` overrides the shared installer for direct
    `test:<name>` execution. `test:run` uses weighted execution chains with the
    shared installer: a chain advances independently when its preceding task
    finishes, without a whole-batch barrier. Direct tasks never pull other
    packages into their closure. Package-specific `after` prerequisites apply
    to both paths; the aggregate waits for every chain tail and extra test.
- `test-playwright.nix` - Playwright e2e tasks
- `vercel.nix` - Vercel deploy tasks
  - Static and build-mode deploys delegate provider behavior to `ci-tools deploy vercel`.
  - Build-mode tasks pass root-directory/build-env config to `ci-tools`; `ci-tools`
    owns `vercel pull`, `vercel build`, prebuilt output validation, deploy,
    aliasing, workflow-report records, and GitHub outputs.
  - Optional deployment `assetManifest` (CLI `--asset-manifest PATH`) is a local
    JSON array of root-relative URL paths, for example
    `["/index.html", "/assets/main-abc.js", "/assets/lazy-def.js"]`.
    Generate it in `afterTask`, outside `staticDir`; it is not copied to public
    output. Include HTML and all required bootstrap/lazy assets.
  - The pinned Vercel CLI 60.1.3 supports `--prod --skip-domain`: production
    deployments do not auto-promote. Overrides must support this flag.
    CLI READY proves build completion; before assigning any aliases, ci-tools
    additionally requires HTTP 200 from the immutable deployment root and every
    manifest path, rejecting HTML fallbacks for asset paths. Probes run six at a
    time within the existing ten rounds, two seconds apart; readiness failure
    leaves aliases unchanged. Each production hostname is assigned once.
    This cannot guarantee simultaneous alias propagation across edge locations;
    consumers remain responsible for compatibility with previously served HTML.
    When `productionDomains` is omitted or empty, project production domains are
    discovered through the paginated provider API; branch and custom-environment
    domains are excluded. Protected previews now also undergo immutable URL
    readiness: configure `protectionBypassEnv` with the existing bypass secret.
- `cloudflare-workers.nix` - Consumer-built Cloudflare Workers deployments
  - Provides `cloudflare-workers:deploy` and
    `cloudflare-workers:deploy:<target>`. Deployment configuration declares
    required `name`, `workerName`, and `config`, plus optional `cwd` and
    `productionDomains`; `afterTask` points to the consumer-owned build
    prerequisite. `workerName` identifies the existing Worker script for the
    API lookup before Wrangler and is passed to Wrangler as `--name`.
    `config` is resolved relative to `cwd`. Supply `ciToolsBin`; select Wrangler
    with `wranglerPkg` or `wranglerBin` when overriding the module default.
    The invoking process environment is inherited by build hooks; deployment
    `env` overrides apply only to deploy, not to the preceding build.
  - Uses `ci-tools deploy cloudflare-workers --target NAME --worker-name WORKER
    --config PATH --cwd DIR --mode prod|pr --wrangler-bin BIN`; PR mode requires
    `--pr N`.
    Repeat `--production-domain HOST` for expected production hostnames.
    Custom-domain desired state belongs in Wrangler configuration, not in an
    additional domain API reconciler.
  - `--auth-token-env` defaults to `CLOUDFLARE_API_TOKEN`;
    `--account-id-env` defaults to `CLOUDFLARE_ACCOUNT_ID`. Pass environment
    variable names, not credential values, through configuration.
    Module option `cloudflareApiBaseUrl` forwards `--cloudflare-api-base-url`
    and defaults to `https://api.cloudflare.com/client/v4`; override it for a
    fake provider endpoint in integration tests.
  - Production uses Wrangler deploy; PR mode uploads a Worker version and
    reports its stable preview alias and immutable preview URL.
  - Worker code and Wrangler configuration are executable inputs. Never use a
    fork PR or `pull_request_target` job with these credentials, even when the
    build was performed separately.
  - Use the reusable Genie job helper, rather than guarding only the deploy
    step:

    ```ts
    import { cloudflareWorkersDeployJobs } from './genie/deploy-preview/cloudflare-workers.ts'

    const deployJobs = cloudflareWorkersDeployJobs({
      targets: [{ name: 'web' }],
      runner: ['ubuntu-latest'],
      baseSteps: checkoutAndSetupSteps,
      commentBaseSteps: checkoutAndSetupSteps,
      env: {
        CLOUDFLARE_API_TOKEN: '${{ secrets.CLOUDFLARE_API_TOKEN }}',
        CLOUDFLARE_ACCOUNT_ID: '${{ secrets.CLOUDFLARE_ACCOUNT_ID }}',
      },
      runDevenvTasksBefore,
    })
    ```

    `checkoutAndSetupSteps` and `runDevenvTasksBefore` are consumer workflow
    setup inputs. Spread `deployJobs` into the workflow's jobs and configure
    the matching Nix deployment target. The helper admits only main pushes and
    same-repository PRs at the **job boundary**; optional `deployCondition`
    further restricts access and cannot replace that predicate. Credentials
    stay in the deploy job environment, not the workflow-global environment.
    Same-repository PR code must be trusted by the repository's access policy.
    Report collection, rendering, and managed PR comment publication reuse the
    workflow-report tasks; the comment job receives no Cloudflare job env.

  - Cloudflare Workers live E2E is intentionally not exercised by this
    integration. No live deploy/domain validation is claimed. See the
    [provider specification](../../../context/ci-tools/spec.md#cloudflare-workers-provider)
    for the executable-code trust boundary and live-test authorization scope.
- `workflow-report.nix` - Workflow-report tasks
  - Provides `workflow-report:collect-bundle`,
    `workflow-report:render-comment-body`, and `workflow-report:publish`.
  - CI should pass event context and paths through environment variables while
    these tasks own `ci-tools workflow-report ...` invocation and PR comment
    lookup/publication behavior.
- `bun.nix` - Bun tasks (legacy)
- `context.nix` - Context directory tasks
- `lint-genie.nix` - Genie lint tasks
- `worktree-guard.nix` - Git hook: prevent commits on default branch (optionally enforce linked worktrees)

## `local/` - Effect-Utils Specific

These tasks are **local to the effect-utils repo** and NOT meant for reuse.
They assume the effect-utils repo structure and are not exported in flake.nix.

### Characteristics:

- **Hardcoded paths** (e.g., `packages/@overeng/*`, `devenv.nix` location)
- **Repository-owned parameters** - local policy stays in this checkout
- **Not exported** in flake.nix
- **Repo-specific logic** that wouldn't make sense elsewhere

### Available Modules:

- `devenv-module-tests.nix` - CI task that runs shell tests for reusable task modules

### Module shell-test scheduling

`devenv-modules:test` discovers every `shared/tests/*.test.sh` and requires each
script to appear exactly once in `genie/ci-workflow/test-platforms.json`'s
`moduleScripts` classification. The Nix import and shell dispatcher both reject
missing, stale, duplicate or overlapping entries before dispatch. Darwin runs
only Darwin-sensitive scripts; Linux and an unset platform run the complete
catalog, except entries marked `fullProfileOnly: true` are excluded when
`EFFECT_UTILS_CI_TEST=1`. In particular, `notion-integration-ci.test.sh` needs
the full profile's Notion task definitions: full-profile `check:quick` and
`check:all` run it through `test:notion-integration:ci-skip`, independently of
the platform-selected module-test aggregate.
The unit graph guard checks direct `devenv tasks run` lines in unit-selected
scripts, including literal shell-array task arguments, against evaluated task
names before executing tests. This cheap scan is not a general shell parser;
embedded fixture/stub strings and dynamically computed task names are outside
its scope. Platform/profile classification is independent of parallel-safety
admission.
`local/devenv-module-tests.sh` runs selected unaudited and shared-checkout state
scripts serially before starting a bounded worker pool for explicitly admitted
scripts. Only admitted scripts are ordered longest-first, with lexical
ties and weight one for scripts without a declared duration. Both phases keep
running after failures. The aggregate fails if any script fails, and stderr
records each script's UTC start/end timestamp, scheduling class, and original
exit status. Stdout and stderr are not discarded. The Nix task pins Bash,
GNU date, jq, and xargs; the runner uses the GNU/BSD common
`xargs -0 -n 1 -P <workers>` interface rather than Bash-version-specific `wait -n`.
Worker failures, including exit 255, are normalized only at the xargs boundary
so xargs cannot stop dispatching the remaining scripts. The supervisor waits
for the complete pool on ordinary failures and on INT/TERM to the supervisor.

#### Isolation admission audit

The parallel admission list is fail-closed: a newly platform-classified script
runs serially until its side effects have been reviewed. The audit at
[`1f4b2947`](https://github.com/overengineeringstudio/effect-utils/commit/1f4b2947b8cfe2617e34ade8e5fafb63fd2c5587)
admitted 42 of the original 43 scripts. Every admitted script runs in a
separate Bash process, preserving cwd/environment isolation. Their ownership
boundaries are:

- **Read-only checkout policy/inventory:** `buck2-no-python-actions`,
  `buck2-stage0-source-inputs`, `devenv-eval-source-roots`,
  `devenv-task-env-boundary`, `nix-cli-no-hash-refresh`, and
  `observability-capture`. Negative controls, when present, write only mktemp
  fixtures; none starts a checkout-owned Buck daemon.
- **Nix evaluation/copied sources:** `buck2-capability-source`,
  `buck2-rules-source`, `check-module-options`, `setup-module-options`, and
  `workflow-report-module-source`. Source mutations affect copies under
  mktemp, not the checkout. Store realization uses `--no-link`; concurrent Nix
  store access remains Nix-daemon-owned, with no store GC or checkout result link.
- **Private state/fixtures:** `buck2-rust-deps`, `changeset-check-bodies`,
  `devenv-eval-input-budget`, `megarepo-lock-sync`, `megarepo-status`,
  `pnpm-source-input-staging`, and `setup-cache`. Generated graphs, fake Cargo
  homes, SQLite databases, manifests, caches, and source staging all live below
  each script's mktemp root.
- **pnpm behavior:** `pnpm-gvs`, `pnpm-nested-roots-and-source-inputs`,
  `pnpm-shared-store-reuse`, `pnpm-source-input-refresh.integration`,
  `pnpm-task-smoke`, `pnpm`, and `test-task-smoke`. Stores and projections are
  fixture-local, including the deliberately shared/concurrent pnpm store:
  "shared" means shared between that script's fixtures, not between scripts.
  Smoke installs use private homes and fake providers; no repository install
  or repository node_modules mutation is scheduled.
  Shared-store pnpm subprocesses use the managed install umask helper, preserving
  their caller's umask. An explicit `0077` caller exercises auto import alongside
  the existing forced-hardlink, reflink, mutation, and concurrent install proofs.
  The shared-store reuse proof reports the failing command and line, pinned
  pnpm version, fixture store paths, and pnpm logs before fixture cleanup.
  Diagnostics preserve the original nonzero exit; they do not normalize
  failed assertions or retry installs.
- **Genie:** `genie-compiled-staging` and `genie-module-options`. Compiled output,
  generated JSON, task receipts, and scratch Git repositories are private.
  The compiled fixture reads repository node_modules through a symlink but
  writes its compilation/import staging into mktemp.
- **Lint/plugin fixtures:** `lint-no-tailwind`, `lint-oxc-file-list`,
  `oxlint-plugin-injection`, and `oxlint-rule-policy`. Repository policies and
  immutable plugin products are read; malformed inputs, generated task code,
  argument captures, and plugin overrides are private fixture files.
- **Trace adapters:** `otel-instr-gating`, `otel-run`, and
  `otel-scrape-oxfmt-wrap`. Adapters/providers are fixture stubs; capture files,
  homes, spools, and summaries are private, not the live observability backend.
- **Lock checking:** `flake-lock-duplicates` builds a no-output-link task wrapper
  and checks lockfiles inside its private workspace.
- **Pipeline/report/provider fixtures:** `pipeline-run`,
  `workflow-report-task-e2e`, and `deploy-task-e2e`. Git state, OTLP spools,
  GitHub outputs, summaries, and provider logs are private. The deploy fixture
  binds its local API to port 0 and stops its owned API process; it does not
  claim a fixed port or call a live deploy provider.
- **SecretSpec:** `secretspec-native-tasks` realizes a no-output-link stub
  package environment and uses a private home/repository/capture per fixture;
  it does not call a real provider or fetch secrets.

The three native lifecycle fixtures are also admitted. Starting daemons is not
itself shared-state access; ownership of their mutations is what matters:

- `buck2-capability-daemon.test.sh` owns a private HOME, temporary Buck roots,
  explicit isolation names, and a short private Watchman socket. Every Buck
  startup, migration stop, and cleanup names that private HOME/root/isolation.
  Every Watchman operation names its private socket; startup, state, config,
  log, PID file, and native shutdown are fixture-owned.
  Steady rotation still requires the same daemon, the new output, and the
  materialized capability input. Native watcher evidence must report either
  `capabilities//defs.bzl` in `FileWatcherEnd.stats.events`, or (Watchman only)
  boolean `FileWatcherEnd.stats.fresh_instance=true`, which triggers rehashing
  rather than requiring a per-path event. Synthetic predicate cases cover both
  alternatives and rejection of missing/untyped evidence; they are not native
  recrawl qualification receipts. On failure, the fixture copies its private
  Watchman log and captured native events before deleting temporary state into
  a private `capability-daemon.*` directory under `CAPABILITY_TEST_EVIDENCE_DIR`
  (default: `$XDG_STATE_HOME/buck2-cache-reports/capability-daemon`, falling back
  to `$HOME/.local/state`). Only the receipt path is printed; logs remain private.
- `buck2-capability-publish.test.sh` owns its publication roots, lock files,
  synthetic Buck state, and HOME. The five competing publishers and crash
  victim all use those roots; signals/cleanup address only captured fixture
  PIDs. Failure diagnostics read native process metadata without mutating
  other processes. Retention writes/prunes only `capability-publisher.*`
  evidence directories, not any other suite script's fixtures or evidence.
  Nix GC-root queries/registrations name that fixture's own absolute root links.
- `worktree-teardown.test.sh` has a unique canonical mktemp parent for all Git
  worktrees, editor publications, and nested-checkout/collision probes. Although
  Buck state is under the caller's `$HOME/.buck/buckd`, its keys include those
  unique absolute checkout paths. The production teardown kills only the
  selected root's direct isolations and deletes only their shallow files/root
  leaf, never a shared ancestor directory. Cache entries use fixture-specific
  root hashes below its private `XDG_CACHE_HOME`. Watchman startup/shutdown uses
  the fixture's private socket; production release performs only `watch-del`
  for the selected fixture root, even if its no-spawn client reaches an ambient
  service in the fixture's no-Watchman branch. No whole-service/global watch
  deletion is issued.

The remaining original serial script is `devenv-task-graph.test.sh`: it invokes
`devenv tasks list --json` at the real checkout, using that checkout's Devenv
evaluation/cache state. All unaudited additions also remain serial.

`devenv-module-tests-runner.test.sh` is also serial. Its FIFO-gated fixtures
exercise the actual runner, including explicit daemon/publisher/teardown
admission and the graph-check serial barrier: four-worker bounds, the
three-worker fallback, longest-first dispatch, continued
dispatch after either worker or the serial phase fails, exit-255 coverage,
per-script verdicts, cwd/environment isolation, complete child cleanup/reaping,
unknown filenames with spaces, empty/missing suites, and draining after
supervisor TERM.

#### Declared scheduling policy and evidence

[`genie/ci-workflow/test-scheduling.json`](../../../genie/ci-workflow/test-scheduling.json)
is the checked-in scheduling authority. Its `workers` setting defaults to four
for both source-task chains and module-test workers. Change this one setting
to three for the lower-concurrency fallback; no runtime timing download or
environment-dependent worker override changes the CI policy.

The table's positive integer weights round up observed Darwin seconds from
[run 37886131764](https://github.com/overengineeringstudio/effect-utils/actions/runs/37886131764).
Missing weights use one, so newly selected tasks still execute. Source tasks
are assigned longest-first to the least-loaded chain; ties are deterministic.
Editor publication starts the longest declared views first in its existing
four-worker publisher, without changing authority, snapshot validation, or
commit serialization.

Editor publication derives workspace dependencies from `pnpm-lock.yaml`.
Importer-relative `link:` resolutions and lockfile-root-relative injected
`file:` snapshots (including snapshot suffixes) must resolve to an existing
workspace importer; unresolved workspace dependencies fail closed.

| Observed Darwin phase/script | Seconds |
| ---------------------------- | ------: |
| Module task, two workers     | 162.926 |
| `worktree-teardown`          |  50.859 |
| `buck2-capability-publish`   |  46.243 |
| `buck2-capability-daemon`    |  36.662 |
| `pnpm-task-smoke`            |  35.419 |
| `pnpm-gvs`                   |  21.660 |
| `pipeline-run`               |  18.069 |
| Source whole-batch chain     | 135.347 |
| Editor test publication      | 164.919 |
| Final Buck collector         |   1.642 |

**[INFERENCE]** Holding these observed durations fixed, four longest-first
module workers give about 77 seconds including the serial prefix, and four
weighted source chains give about 72 seconds. Together they could shorten the
critical test tail by about 86 seconds. This is a scheduling model, not a
measured four-worker speedup: increased CPU, Nix evaluation, filesystem, or
daemon contention can lengthen individual tasks. Changing only one branch
cannot realize their combined modeled saving.

The run's host sampler saw a peak summed process RSS of 15.66 GiB on 28 GiB,
no observed compression/pageouts, and peak summed process lifetime-average
CPU of 1164.9% on 12 CPUs. CPU is not interval utilization, and peaks have no
phase timestamps. The four-worker choice requires an actual merge-group
observation; use the declared three-worker fallback if contention warrants it.

Focused verification (inside the pinned development shell):

```sh
bash nix/devenv-modules/tasks/shared/tests/devenv-module-tests-runner.test.sh
devenv tasks run devenv-modules:test --mode single
```

The aggregate command also retains all real Buck daemon, publisher, and
worktree-teardown scenarios. Compare complete start/end verdict records and
the task duration on both Linux and Darwin; do not infer performance from the
focused scheduler fixture alone.

## `lib/` - Shared Utilities

Helper functions used by task modules:

- `cache.nix` - Task caching utilities
- `cli-guard.nix` - Guarded task-owned CLI wrappers
- `trace.nix` - Task tracing wrappers

## Task Output

devenv renders a task's **stderr** by default. Its **stdout** is rendered only
when the run opts in — `showOutput = true` on the task, `--show-output`, or
`--verbose`.

That is about what devenv prints to a console, not about what escapes the
process. **Both streams reach a GitHub runner.** Measured on `ubuntu-latest`
with devenv 2.1.2: a `::warning::` emitted from a task became an annotation from
stdout with no opt-in, from stdout with `showOutput = true`, and from stderr —
all three indistinguishable from one emitted by the step itself. So workflow
commands work from either stream, and log grouping does too.

One caveat worth knowing when debugging locally: devenv selects quiet verbosity
when it detects `CLAUDECODE` / `OPENCODE_CLIENT` / `AI_AGENT`, and up to 2.2.x
that also suppressed `showOutput`
([cachix/devenv#3038](https://github.com/cachix/devenv/issues/3038)), so a
task's stdout could look missing inside a coding agent while being perfectly
visible in CI. Fixed upstream in 2.3: explicit `showOutput = true` /
`--show-output` now streams even at quiet verbosity. On older CLIs, use
`DEVENV_NO_AI_AGENT=1` or `--verbose` when measuring.

## Adding New Tasks

### For Shared Tasks:

1. Create file in `shared/<name>.nix`
2. Make it a function that accepts configuration parameters
3. Document usage in this README
4. Export in `flake.nix` under `devenvModules.tasks.<name>`
5. Keep it generic - no hardcoded paths

### For Local Tasks:

1. Create file in `local/<name>.nix`
2. Define tasks directly (no parameterization needed)
3. Import directly in `devenv.nix` via relative path:
   ```nix
   imports = [ ./nix/devenv-modules/tasks/local/my-task.nix ];
   ```
4. Do NOT export in flake.nix
