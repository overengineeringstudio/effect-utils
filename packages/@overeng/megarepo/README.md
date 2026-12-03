# megarepo

Megarepo (`mr`) composes multiple git repositories into a shared development workspace. It materializes member repos from `megarepo.kdl` into `repos/`, and records exact commits in `megarepo.lock` when you explicitly manage the lock.

## Why megarepo?

- Shared worktrees in `~/.megarepo` avoid duplicate clones across workspaces
- `megarepo.kdl` declares branch or tag intent (KDL v2 format, hand-written)
- `megarepo.lock` records exact commits for CI and reproducible setups
- Workspace sync and lock management are separate operations

## Quick Start

```bash
mr init
mr add effect-ts/effect
mr add effect-ts/effect#v3.0.0 --name effect-v3
mr add ./packages/local-lib --name local-lib

mr fetch --apply
mr lock
```

## Command Model

| Command            | Purpose                                                                   |
| ------------------ | ------------------------------------------------------------------------- |
| `mr fetch --apply` | Fetch configured refs, reconcile workspace, and update `megarepo.lock`    |
| `mr lock`          | Record the current synced workspace state into `megarepo.lock`            |
| `mr apply`         | Apply `megarepo.lock` exactly, using commit worktrees for reproducible CI |

## Typical Flow

```bash
mr fetch --apply

# work in repos/*

mr lock
git add megarepo.lock
git commit -m "Update megarepo lock"
```

To intentionally move dependencies forward:

```bash
mr fetch --apply
```

For CI:

```bash
mr apply --git-protocol=https
```

For authenticated HTTP(S) clones, configure a Git credential helper (for example,
`gh auth setup-git`) or use SSH. Megarepo rejects HTTP(S) userinfo in member
configuration, lock files, and `mr add` inputs, including username-only tokens and
percent-encoded credentials. Errors show only `https://***@host/...` and explain
how to migrate to a credential helper or SSH. Remove embedded credentials from
existing configuration or lock files before running commands; accepted source identities are
never rewritten. SSH URLs (including scp-style `git@host:path`) are unchanged.

`mr check` accepts GitHub member Nix inputs using either `github:OWNER/REPO`
or `git+https://github.com/OWNER/REPO?rev=<40-character-sha>&shallow=1`.
The latter avoids GitHub archive fetching; optional `ref` and `dir` query parameters may
appear in any order. Source and lock suggestions preserve `dir`. Git transport must match the member repository
(case-insensitively) and exact locked member commit. Both Nix lock sections must
use shallow HTTPS Git sources, with complete locked fetch metadata. Other Git
hosts, transports, duplicate or unknown URL parameters are not accepted. Rejected
lock attributes are reported by section and key (for example, `original.submodules`).
Lock synchronization compares repository identity case-insensitively as well.

### Standalone Nix lock synchronization

Check or update standalone flake locks from an already resolved root input, or
select a revision explicitly. Ref intent stays unchanged unless `--ref` is supplied.
For example, with a root `nixpkgs` input tracking `github:NixOS/nixpkgs/nixos-unstable`:

```bash
mr lock-sync --input nixpkgs --lock flake.lock --lock nix/tool/flake.lock
mr lock-sync --input nixpkgs --lock flake.lock --lock nix/tool/flake.lock --write
mr lock-sync --input nixpkgs --rev <40-character-sha> --lock flake.lock --write
```

`--rev` accepts a full 40-character Git SHA and requires a GitHub input whose
`original` declares a tracking ref. Git fetches that ref into a temporary bare
repository and verifies that the requested commit is its ancestor; repository
access is required, and failed ancestry checks stop the operation. Nix prefetch
supplies the actual locked metadata for the revision; write mode updates the
authority root and selected standalone locks together atomically, preserving
`original.ref`.
Without `--write`, no locks are written and requested-revision drift fails the check.

For an atomic member repin, use
`mr lock-sync --input library --member library --ref feature/published --rev <40-character-sha> --write`.
`--ref` proves reachability from that exact published GitHub branch and aligns
matching lock originals and Nix source declarations from the old or requested branch.
`--member` includes the megarepo config, member resolutions (including same-repository
aliases), and both existing root locks in the same validated transaction. SHA-pinned
aliases keep SHA intent and pin status. Without `--rev`, member mode also checks
member and secondary-root drift against the current root resolution.

Repeat `--lock` to select exact repository-relative `flake.lock` paths, not globs or
Git pathspecs. This lets active consumers share the root resolution while archived
locks with intentionally different refs stay outside the synchronization scope.
Missing, absolute, and repository-escaping selections fail before any writes.
Without `--lock`, Git discovery checks all tracked and non-ignored standalone
flake locks. `--lock` still selects only the standalone cohort: with `--rev`, the
authority root always participates, even when it is not selected by `--lock`.
The authority defaults to `devenv.lock`; use `--root-lock flake.lock` when the root
flake lock is authoritative. See the
[command reference](docs/commands.md#mr-lock-sync) for validation and write behavior.

## Directory Layout

After `mr fetch --apply` and `mr lock`:

```text
my-megarepo/
├── megarepo.kdl
├── megarepo.lock
└── repos/
    ├── effect -> ~/.megarepo/github.com/effect-ts/effect/refs/heads/main/
    ├── effect-v3 -> ~/.megarepo/github.com/effect-ts/effect/refs/tags/v3.0.0/
    └── local-lib -> ./packages/local-lib
```

Branch worktrees use raw Git ref paths in the store, for example `feature/foo` becomes `refs/heads/feature/foo/`.

New store namespace directories and authorized workspace member roots use mode `0755`,
independent of the caller's umask. Existing directories retain their permissions; creating
a namespace does not repair permissions on pre-existing store directories.

Store enumeration skips non-directory entries in host, owner, repository, and ref namespaces.
It emits a warning with the entry's path and type instead of aborting `mr store gc`; these
foreign entries are never removed. Existing symlink handling is unchanged.

`mr store status` reports a `common_bare_worktree_config` warning when a repository's
common config enables `extensions.worktreeConfig` and contains `core.bare`. Git then
shares that setting with linked worktrees; `core.bare=true` prevents ordinary worktree
operations. Acquisition callers (`mr add` with sync, `mr fetch`, `mr apply`, `mr lock`,
`mr config pin`, and store add/new/lease) preflight selected existing repositories before
manifest/lock writes, fetches, preparation markers, or directory creation. Low-level creation
and rehome paths also refuse before mutation. Errors name the affected repository and
`mr store fix` command. The fix removes only
`core.bare` from the common config under the repository writer lock, preserving
`extensions.worktreeConfig`, `core.logAllRefUpdates`, and other settings. Repeating the
fix is safe.

Dry-run JSON includes `candidateSha256` over each would-act row and its captured deletion identity; `planSha256` is unchanged.
Single-candidate plain removals also re-collect and classify their owner under the owner lock and activation lease,
then compare fresh evidence against approval before deleting with the original planned identity.

`mr store gc --candidates-file candidates.json --output json` applies a strict `{ path, candidateSha256 }` array (no unknown fields or duplicate paths).
One census orders plain removals; the shared locked/leased verification above authorizes each deletion. Archives, reaps, merged worklogs, and missing deletion identity yield `unsupported-kind`.
Changed/missing/ineligible candidates skip independently; failures continue but exit nonzero. JSON and human output expose tagged `candidateOutcomes` and `candidateCounts`.
This mode excludes `--expected-plan`, `--candidate-path`, `--dry-run`, `--all`, `--force`, `--generated-artifacts`, and `--budgets`.

## Generated artifact cleanup

`mr store gc` can plan old generated directories in registered, clean, inactive store worktrees,
then apply exactly one candidate from that immutable plan:

```bash
mr store gc --generated-artifacts --dry-run --output json
mr store gc --generated-artifacts --expected-plan <sha256> --candidate-path <path> --output json
```

Configure the host at `$MEGAREPO_STORE/.state/gc-config.json`:

```json
{
  "generatedArtifacts": {
    "enabled": true,
    "retentionMs": 86400000,
    "allowlist": ["node_modules", ".direnv", "target", "storybook-static"]
  }
}
```

The allowlist may contain only the compiled canonical classes, including `storybook-static`.
Activity is captured directly from `st3 agents ls --all --json`, each agent's
`st3 subject show <id> --json` `actual.workspace`, and `pty list --json --tags`.
The agent-page reader accepts both `st3.client.v0` and `fractal.client.v0` envelopes.
There is no external activity manifest to configure. By default `st3` and `pty` are resolved
on PATH. Set `MEGAREPO_GC_ST3_BIN` and `MEGAREPO_GC_PTY_BIN` to explicit executable paths
(for example Nix store paths in a systemd unit). A configured executable that cannot be run
produces `unknown`; it never falls back to another binary on PATH.

Active workspaces and all retained PTY records protect overlapping worktree paths, including
exited or vanished sessions, nested cwds, and composed workspace roots. A terminal PTY record
continues to own its workspace until the record is removed; process exit alone does not release
its conservative GC protection.

Missing, invalid, incomplete, timed-out, or unreadable activity evidence produces `unknown`.
Each bounded command invocation observes the native live surface. st3's snapshot `created_at`
is the last incorporated claim's timestamp, not request time, so an idle projection is not
rejected merely because that timestamp is old.
A candidate must also contain no Git-tracked files (including force-added files beneath ignored
directories), be Git-ignored, older than the retention window, absent from Megarepo's live set,
and inside a clean registered worktree with no live process cwd. An unavailable native process
probe also produces `unknown`. A capped, timed recursive scan uses the newest nested mtime;
symlinks or incomplete scans produce `unknown`. JSON results retain the same shape and distinguish
`would-delete`, `deleted`, `keep`, and `unknown` with a deterministic `planSha256`.
Application recomputes the complete plan, requires the exact digest and a unique candidate, then
revalidates and removes only that candidate under its owner-worktree lock and its deletion lease.

### Build-output budgets

A host policy can cap per-class build output across every store worktree and evict least recently
written idle roots until each class is back under budget:

```bash
mr store gc --budgets /etc/megarepo/build-output-budgets.json --dry-run --output json
mr store gc --budgets /etc/megarepo/build-output-budgets.json --expected-plan <sha256> --candidate-path <root> --output json
```

Effect diagnostic logs go to stderr, including store-enumeration warnings about loose files.
With `--output json` or `--output ndjson`, stdout contains only the command payload, so it
can be piped directly into tools such as `jq`. Human-mode presentation remains on stdout.

Budget discovery also admits registered worktrees outside `refs/`, including hidden directories,
after canonical deduplication and verification of their `.git` and common repository ownership.
Branch, detached and full symbolic-ref identities come from Git, not directory names.
External registrations, unsafe paths and broken ownership are excluded with stderr diagnostics;
incomplete internal discovery prevents eviction.
These additional roots never enter whole-worktree GC or archive discovery.
These roots remain observation-only unless the admitted activity manifest explicitly declares
`processWorktreeCoverage: "registered-worktrees"`; store-wide process roots alone are insufficient.
`processWorktreeCoverage: "layout-worktrees"` covers only the conventional
`refs/heads|tags|commits/...` worktrees discovered by whole-worktree GC, not these additional roots.
Admission verifies the admin directory's canonical `.git` backlink and matching registration HEAD.

`--budgets` cannot be combined with `--generated-artifacts`, `--all`, or `--force`. The policy is
decoded strictly before the store is inspected: an unreadable file, unknown `schemaVersion`, or
malformed field exits non-zero and deletes nothing. Its shape is:

```json
{
  "schemaVersion": "megarepo.build-output-budgets.v2",
  "host": "build-host",
  "storeRoots": ["/var/lib/megarepo"],
  "quotaBytes": 824633720832,
  "idleRetentionMs": 86400000,
  "classes": {
    "cargo-target": { "budgetBytes": 85899345920, "paths": ["target", "**/target"] }
  },
  "worklog": { "path": "tmp/worklog", "teardown": "delete" }
}
```

`<name>` matches only at the worktree root; `**/<name>` also matches nested directories without
crossing symlinks, mount points, `.git`, another class root, or `tmp/worklog`. Scans are bounded by
an entry cap and deadline; an incomplete scan reports the class `scanStatus: "scan-incomplete"` and
its rows `unknown`, independently of `keptByReason`.

Accounting sums allocated bytes (`st_blocks * 512`) over unique `(dev, ino)` pairs without
following symlinks, so hardlinked files count once. Reflinked or deduplicated blocks still count
as allocated per file: on ZFS or other copy-on-write filesystems, the physical savings of block
cloning are not visible to `du` or to this accounting, and evicting a reflinked root can free fewer
bytes than reported. ZFS also allocates lazily per transaction group: fresh writes can under-count
until the next txg commits, even after file synchronization, so budget eviction can lag one hygiene
cycle. Per class, roots are evicted in ascending newest-write order until the
projected total fits the budget. Only proven-idle roots are candidates: no live process
cwd/root/fd/maps inside the worktree, no held `mr store lease`, no active agent claim, newest write
older than `idleRetentionMs`, Git-ignored with no tracked file, and canonically contained in the
worktree. Any unknown keeps. When nothing idle remains, the class reports
`over-budget-no-idle-candidate` rather than evicting live work.

JSON output is the `megarepo.build-output-budget-plan.v3` document: `planSha256`, the candidate
`results`, and `classes` keyed by class name with `totalBytes`, `budgetBytes`,
`idleCandidateBytes`, `evictedBytes`, `projectedBytes`, `keptByReason`, `scanStatus`, and `status`
for exporting gauges. Application holds the owner-worktree lock and deletion lease, recaptures
native agent/actual/retained-PTY evidence alongside process activity on every check. Unknown or
incomplete native capture keeps all candidates. The digest binds native reader version,
coverage and completeness, not transient capture IDs or timestamps. Application recaptures
activity on the admitted process epoch, replans completely, requires the same digest, and re-checks every
idle predicate on the one candidate before deleting it.
Rows carry a `kind`: `worktree` retains `repo`, `ref`, `refType` and `workspacePath`;
`symbolic` refs retain the full Git ref name. The `repo-build-output` schema instead carries
`containerPath` and `outputRoot`, without ref fields. A class may select these independently with
`repoRoots: "*-target"` instead of (or alongside) worktree `paths`. Only immediate directories
are admitted, never symlinks, mount crossings or registered-worktree overlaps.
Repository outputs require `processRepoOutputCoverage: "repo-build-outputs"` and either
`processWorktreeCoverage: "registered-worktrees"` or `"layout-worktrees"` in admitted activity.
The latter requires a complete registration census with every worktree inside the conventional layout.
Raw worktree admin entries must also reconcile with that census; missing or unreadable backlinks keep outputs.
They also require the standard `CACHEDIR.TAG` signature, not merely a marker filename or a failed Git check. Seats/PTYs anywhere in the
container veto all its outputs. Process claims protect overlapping roots in either direction:
an output root, a directory below it, or its containing repository all keep the output.
Unknown evidence keeps. Repository outputs containing `.git` or a bare repository boundary
are never eligible, including when the output root itself is a bare repository.
Apply acquires exclusive canonical container admission first, then sorted worktree leases,
and re-enumerates registrations under those leases. Admission stays held through removal;
every lease is released on exit. Git boundaries and registry identity are checked again.
Repository admission supports kernel shared/exclusive flock controls, separate from Git writer
locks. Controls persist: never unlink them, which would split ownership.
Activation (`mr store lease`) and every mr creation path acquire a shared canonical repository
fence before the exclusive worktree lease. Shared holders coexist and nest; exclusive
reclamation refuses while they hold admission. A prospective owner requires `--repo-path`
pointing to an existing verified repository/worktree. External tools must use this protocol
before publishing coverage; tools bypassing it remain a registration race.
Both kinds carry `livenessKey` and `admissionIdentity`; the digest binds version, ownership,
census admission and process coverage. Old/unversioned policies and receipts are rejected:
consumers must decode v2 owner kinds and regenerate plans instead of reusing v1 hashes.
On Linux, deletion pins directories with no-follow file descriptors through quarantine and
recursive removal. Mount boundaries are identified by each pinned fd's `/proc/self/fdinfo`
`mnt_id`, not `st_dev`: overlayfs can report underlying-layer devices for ordinary files.
Files and symlinks are unlinked without traversing them, so their devices are irrelevant.
Mounts above the admitted root (including a dedicated store dataset) are allowed and pinned;
a different mount inside the deletion subtree refuses recursive traversal.
Replacing an ancestor with a symlink cannot redirect removal outside the verified tree;
changed identities or unavailable primitives refuse deletion. The same boundary protects
worktree and merged-worklog teardown.

The native `beforeRemove` guard receives an engine-minted, immutable `OwnedDeletionPins`
view. Capture all-UID holder evidence **inside** that guard, after pin acquisition. Only
an `fd` reference matching an actual owned `(pid, fd, dev, ino)` is exempt from self-use;
another fd from the same process, or any cwd/exe/map/mount reference, still vetoes.
No caller-supplied ignore list or PID-wide exemption is accepted. The view's `has`
predicate is revoked when the guard completes, fails, is interrupted, or throws; retained
views do not authorize later actions. This seam is not census or deletion authorization.

`withVerifiedDirectoryPins` uses that same acquisition engine for a non-deleting transaction
across multiple recorded directory chains (for example, payload and Git administration).
It acquires every chain before `prepare`, revokes all callback evidence when prepare exits,
revalidates every chain, then calls `commit` while every fd remains held. Commit receives
only the prepared value, never native chains. No rename, unlink, rollback or production
authority is added. Prepare must durably leave intent UNKNOWN/HOLD; only commit may publish
READY. A crash before verification therefore leaves intent on HOLD. Callers must hold their
own continuous action lease and perform fresh Git, owner/seat, consumer and all-UID checks;
open descriptors do not prevent another actor renaming a path. Physical deletion still uses
the existing private post-verification deletion adapter.

`assertWorktreeHolderEvidenceFresh(response)` rereads the actual Linux boot and boottime
and validates the fixed evidence lifetime and completeness metadata. In-use and retained-byte
references remain intact. It neither authenticates evidence nor proves absence, exclusion,
or mutation authority. Callers must independently authenticate evidence and maintain continuous
action custody, then recheck immediately before the final action.
Centisecond uncertainty is conservative: captures must finish at or before the sample's lower
bound, and evidence must remain unexpired beyond its upper bound.

`readWorktreeHolderEvidence({ client, targets })` invokes the caller-qualified immutable Rust
client's `--client-v1` route with an empty environment and scoped child lifetime. It bounds
requests and output, requires successful exit and valid UTF-8, binds the complete response to
its nonce, producer, policy, ordered canonical paths and exact directory identities, then
rechecks freshness. Configuration must come from the normal qualified provider owner; path
shape alone is not authentication. This API does not enroll a service, establish host-wide
absence, pin directories, maintain exclusion, authorize deletion, or activate the pool.

On ordinary filesystems, plans bind each ancestor's mount, device, and inode. Overlayfs
directory inode numbers need not persist across dentry eviction (`xino=off`), so overlay
ancestors bind mount ID and absolute path instead. Apply re-pins the complete chain in one
pass and binds its freshly observed device/inode identities for all subsequent race checks.
This does not prove continuity of an overlay directory between plan and apply; budget apply
also recomputes content fingerprints and authority under the worktree lock and deletion lease.
Unavailable mount evidence fails closed rather than assuming device numbers imply mounts.
Overlay directory accounting/fingerprints use mount/path rather than ephemeral inode numbers;
directories cannot be hardlinked. File allocation remains deduplicated by device/inode.
Lower-backed overlay directories can reject quarantine rename with `EXDEV` when directory
redirects are disabled. Only that overlay-specific failure permits in-place removal, still
through pinned directory fds and with mount/inode checks before descent. An observed failure
after in-place removal starts returns `outcome: "partial"` (`reason: "deletion-partial"`),
without claiming reclaimed bytes. Any failure after quarantine rename also returns `partial`,
with the absolute `.mr-delete-*` directory in `recoverPath` and the native error `code` when
available. GC never renames a partially deleted tree back: entries may already be gone, and a
replacement at the original name must not be overwritten. Only fd-pinned directories gain
missing owner write/execute permission during deletion; files, including CAS hardlinks, retain
their modes.

Deletion attempts append durable JSONL records to `$MEGAREPO_STORE/.state/gc-deletions.jsonl`.
An intent is fsynced before mutation, followed by an outcome (`removed`, `partial`, or `error`);
in-use skips record their veto evidence without attempting removal. Records carry a shared
attempt ID, timestamp, tree path, decision, reason, veto evidence, ignored foreign-process count,
and any errno/recovery path.
The history is append-only and GC never compacts it, so growth is currently unbounded.
Crash-safe concurrent-writer retention is tracked in [#2067](https://github.com/overengineeringstudio/effect-utils/issues/2067).
Abrupt termination may leave only the intent, which proves that the attempt began even if stdout was lost.

Legacy and targeted deletion share the process in-use veto: a readable live cwd or open-file
reference keeps the tree, including active or status-unreadable Buck daemons that remain alive.
Configured workspace-activity manifests and owner deletion leases also protect legacy GC.
Linux GC scans readable processes regardless of UID. Unreadable foreign-UID processes are
counted in `ignoredForeignProcesses`, not treated as holders: store trees belong to the store
owner and unrelated system services are not expected to work in them. Unreadable owner
processes require a bounded `lsof` fallback or trusted lifetime-bound manifest coverage;
otherwise GC keeps with `own-uid-unreadable`. macOS retains the existing bounded `lsof -d cwd`
probe; a failed probe keeps conservatively. Budget and worklog deletion retain their stricter
activity contracts and reject non-Linux hosts with `unsupported-platform`.
Only a lifetime-checked zombie with readable `Threads: 1` is considered exited.
A zombie thread-group leader can still have live threads holding files; multiple
threads or unreadable/malformed thread evidence retain the normal fail-closed probe.
Unreadable own-UID privilege-transition processes have a fixed exemption. `systemd --user`
must have parent PID 1 and match the root system manager's `user@<uid>.service` MainPID,
with the same observed process start time. Its `(sd-pam)` child must name that verified
manager as parent. `sshd-session`/legacy `sshd` must have a readable, stable root-owned
`sshd`/`sshd-session` parent. A mutable process name or argv alone grants no exemption.
The system-manager lookup runs once per scan with a five-second deadline; unavailable
identity evidence keeps the tree. Receipts retain each exemption's PID, start time, command
name, and rule in `exemptProcesses`; readable references still veto, and children are checked normally.

Process probing and rename are not atomic. There is no hard maximum probe-to-rename interval:
receipt fsync and fd-chain setup can intervene, and a new arbitrary holder can start afterwards.
Locks and leases protect cooperating activators, not arbitrary new process references.
Non-targeted archive reaping holds the worktree lock but does not take the owner deletion lease;
plan-bound reaping does. These are residual safety limits, not a guarantee of atomic holder exclusion.
Lease coverage and final-probe boundary work is tracked in [#2066](https://github.com/overengineeringstudio/effect-utils/issues/2066).

`--budgets` itself never removes worktrees or worklogs; budget mode evicts build-output roots
only. The optional `worklog` field is consumed by default GC teardown (below).

Builds that have not written yet are invisible to the mtime and activity checks. Until devenv and
agent activations wrap their builds in `mr store lease --owner-path <worktree>`, such a build is
protected only by the process veto; lease wrapping of activations is tracked in
[the activation integration follow-up](https://github.com/overengineeringstudio/effect-utils/issues/1755).

### Native holder evidence wire contract

`store-worktree-holder-codec.ts` exports the native Rust client's complete typed
version-1 wire schema. Integer identities and boot times stay lossless decimal
strings; unknown/incomplete evidence and retained-byte references remain explicit.
This unbound schema is not an arbitrary JSON authenticator, request-bound decoder
or live census. Schema validation grants neither freshness, absence nor removal
authority; callers must separately bind the nonce, ordered roots, producer and policy.

The request-bound `decodeWorktreeHolderEvidence` accepts only bounded stdout from
the fixed trusted Rust client. It validates the complete wire schema and exact
nonce, producer, policy, ordered unique roots and domain-separated path digest;
oversized, malformed or mismatched evidence fails with a fixed redacted
`HolderEvidenceError`, never the original decoder cause or input.
`HolderEvidenceClientConfig` names the provider path, producer and policy binding.
Successful decoding still does not establish live completeness, pinned identity,
boot freshness or permission to mutate/remove a root; callers must prove these
through the canonical native holder and pin owners.

### Durable pool ownership primitives

Persistent pool ownership uses version-2 store deletion barriers, which do not expire
when their provider exits. Unknown records remain protected; ordinary version-1
lease recovery is unchanged. Detached worktree creation can acquire its native Git
lock atomically. Durable pool records serialize host-store capacity and generation
claims, and retain unknown accounting rather than allocating around uncertainty.
Writable claims invalidate measured accounting until a safe remeasure; new reservations
wait, while other already-reserved ready roots remain claimable. Execution can expand
files, so this accounting ledger is not a hard filesystem quota.

`preparePoolGeneration` holds the reserved root's action lease continuously. It
persists a new generation/nonce with unknown bytes before acquiring all declared
directory pins, runs preparation without GLOBAL held, then verifies every chain
before a short GLOBAL identity/charge CAS publishes READY under the still-held pins.
Unpublished preparation intents retain unknown bytes and their nonce.
Attempts that do not reach verified publication remain HOLD. A publication/durability
error may leave verified READY; never infer failure means unpublished or automatically
retry/repair.
The callback owns fresh Git, GVS and all-UID activity proofs; all required targets
must be declared. This metadata transaction does not reset, remove or activate roots,
and READY does not establish disposable origin or permission to discard ignored data.

This entry point uses an ordinary temporary root lease for an untouched reservation;
it does not adopt an existing persistent version-2 barrier.

`withPoolRootActionLock` separately serializes actions on one physical root using
an owned no-follow sibling control inode, outside resettable contents. Contention
refuses; the kernel releases ownership on process exit without unlinking the control.
The persistent deletion barrier remains installed continuously and is not this
action mutex. Acquire ROOT before container/pins and short GLOBAL epochs; neither
this fence nor transferring a barrier token authorizes Git writes, reset or removal.
Pool operations acquire ROOT, then repository/container and directory pins, then short
GLOBAL ledger epochs. `withPoolState` marks its callback fiber-local: canonical native
lock, pin and root-lease acquisition/adoption refuse inside it, as does another epoch.
Acquire physical resources before entering the callback; keep it to ledger reads/CAS
and persistence. Unrelated fibers remain free to work, and failure/interruption does
not turn the marker into a process-wide fence. These guards are not an IO sandbox.
`beginPoolPreparation` and `finishPoolPreparation` build state transitions only; the existing
`preparePoolGeneration` uses both. Begin can be saved before a physical root exists, without
replacing a persistent ownership barrier. Hold the continuous ROOT action lock and save the
unknown intent under short GLOBAL before creating or changing that root. Finish is not a
physical proof: obtain fresh Git/GVS/holder evidence and verify every chain before saving
its READY candidate under GLOBAL inside the still-held pins. Neither builder acquires locks,
writes the ledger, creates a worktree, or grants reset, execution, or removal authority.

Detached pool creation can pass an explicit `persistentLease` through the existing store owner.
Only a matching canonical barrier path, root, token, version 2, current Linux process birth,
host and store/bare binding admit it; invalid or unknown evidence never falls back to v1.
The existing container and native Git writer fences remain, and registration requires an
absent physical root (including no dangling symlink), never adoption of an existing path.
No barrier is removed, replaced or downgraded. The caller must hold its continuous ROOT
action lock, validate fresh disposable provenance and persist unknown intent before writes;
this admission neither proves a clean/idle root nor authorizes reset, execution or removal.

`beginPoolClaim` makes a non-executing `claiming` intent with a new generation and
private token. A selector reads under short GLOBAL, releases it, acquires ROOT, then
saves the intent under a new short GLOBAL section. A busy ROOT must be skipped
before claiming, never marked UNKNOWN merely to queue behind another action.
These pure functions do not implement ROOT acquisition or a fail-fast scheduler.
Claiming is UNKNOWN/HOLD: `requirePoolLease` refuses it, accounting remains unknown,
and a crash does not make it reusable. Recorded fresh origin, physical birth and
terminal lifecycle consistency are required, but are not fresh native authority.
`finishPoolClaim` accepts the complete saved snapshot, exact owner/install identity
and the caller's tool-observed process actor on the recorded host/boot. It preserves
the intent's generation/token and emits that generation's active claim operation;
the creator PID need not be the current claimant. An actor and owner label are not
authenticated seat authority. The actor-less one-phase claim producer is removed.
Only the physical controller holding ROOT, every verified native/GVS scope and
fresh all-UID/process evidence may publish the leased candidate or grant execution.
Arm updated readers before writers: old v1 decoders reject `claiming` and must HOLD,
not repair or reset it. Explicit host-local service requests own physical execution;
default workspace adapters remain disabled.

Preparation mode is explicit. `pnpm-gvs` uses the normal root-owned `pnpm:install`
and validates its machine-readable doctor report, installed shared GVS paths, exact
source and resolved tool/platform identity. Buck-owned roots use their normal
declared preparation tasks. Their watched `.buck2/capabilities` is a real mutable
directory, not an immutable cell symlink: the inspector resolves the selected
`GENERATION` through `.buck2/capability-roots/<GENERATION>` to its canonical,
read-only Nix profile. It verifies exact copied `defs.bzl`, root `BUCK`, selected
tool trees (including manifest digests and exact immutable symlink targets), and
the selected publication reference set. Retained, unselected tool packages do not
become selected inputs. Missing, redirected or tampered selected inputs HOLD;
profile, selected bytes/targets, provider, config and source history bind READY.
No fictional GVS fields are introduced. Logical root bytes are charged conservatively.
The `mr` product supplies its existing teardown helper through the explicit
`WORKTREE_TEARDOWN_BIN` capability rather than relying on ambient PATH.
Its curated GNU coreutils provider measures apparent logical size, including sparse
and compressed payloads; allocated disk usage and exclusive reclamation are separate.
Linux libc identity uses the declared absolute `MR_GETCONF_BIN` provider; neither
the packaged CLI nor normal source tasks depend on an ambient `getconf`.

`warmPoolRoot` is the fresh detached birth owner used by the host-local service,
not a recovery path. It reserves bounded capacity, holds the continuous native ROOT mutex, persists
unknown accounting and a fresh v2 barrier before creation, and records actual root/admin
inode birth plus the authenticated current leader generation. Its required injected
runner executes normal preparation and declared prewarm tasks with inherited output.
`inspectPoolRoot` returns the mode-specific identity and actual backing paths;
root/admin and any GVS backing chains stay pinned together through verification
and the full-snapshot READY save. Shared GVS roots need valid backing and doctor
evidence, not global idleness; root/admin retained or nonowned references veto.
Only the final read-only boot/clock freshness validation may run inside short GLOBAL;
native acquisition, Git, holder queries and install remain outside it.

Failures retain the persistent barrier and unknown/HOLD state without reset, deletion,
rollback or implicit retry (a durability error can already have published READY).
The initial one-byte logical reservation is a counter, not measured physical usage.
Normally qualified activation roots and the authenticated shared producer remain
operational prerequisites. Nonleader FD references require the paired producer's
generation-bound `KCMP_FILES`/`KCMP_FILE` witness for the caller's actual scoped pin;
unsupported or unproved references fail closed. Colocated admission/native Git
regression definitions alone do not qualify a complete physical warm.
`withPnpmStoreCacheReadLease({ storeCacheRoot })` holds the existing native SHARED
maintenance flock for its complete effect scope, without granting Git-writer authority.
Use the required canonical **unversioned** `storeCacheRoot` from a healthy normal
doctor report; never infer it from versioned `storeDir`, parse opaque storage state,
or fall back when the field is absent/null. It does not create a missing store.
Hold admission through validation and the entire pool USE, including scoped child
completion; do not fork work past the scope. Pinning parent directories alone does
not protect GVS descendants. The exact pnpm provider must be qualified before USE;
upgrading it requires requalifying its GVS install/prune behavior. Approved cache
collectors take the matching EXCLUSIVE maintenance lease. Raw native `pnpm store
prune`, like direct `rm`, is outside this cooperative contract and must not run.

`withQualifiedPoolInstall({ base, path, commit, qualification })(use)` holds the
existing SHARED Store Cache maintenance lease through the normal healthy doctor,
immutable provider version query and complete USE effect. Its required qualification
tuple is the canonical unversioned `storeCacheRoot`, exact immutable `pnpmProvider`
and audited exact `pnpmVersion` (12.17.0 or 12.23.0). Obtain it from that root's normal
install/check qualification; decoding its shape is not qualification evidence.
Unknown versions, aliases, mismatched paths and missing/old/unhealthy doctor fields
refuse USE without a fallback. Provider upgrades require source-behavior and native
requalification, never a minor/patch drift window. Callers still need normal admission,
continuous ROOT/claim/pin and source/history/all-UID authority, with child completion
inside the scope. Raw native `pnpm store prune` and direct `rm` bypass this cooperative
contract. This scope does not enable default adapters or authorize reset/removal.

Pool source identity also binds the raw native HEAD reflog digest and byte length
(`PoolHeadHistory`), not just current HEAD and a clean working tree. Before first
READY, `inspectFreshPoolHeadHistory` admits only zero/source-to-source transitions.
Before any reset, the complete current install identity must equal its recorded
value; old/missing history is HOLD, never adopted or silently rebaselined.
An owned checkout may advance history only with the exact retained prefix and
expected old-to-new transitions. Preparation must preserve that captured result
through final verification and READY publication. These helpers never reset,
enable logging, expire history, or create another authoritative ledger.
The durable fresh-origin/authored bit, source/lease/holder guards and physical pins
remain mandatory. This is not a scanner for shared bare refs, arbitrary plumbing
or out-of-contract logging disablement; reset never removes shared bare objects or
refs. Physical integration and default adapters remain off.

Pool reset may preserve only validated `node_modules` and pool-owned `buck-out`
on the same fresh physical slot, with daemons drained and normal Buck configuration.
The configured Buck reset bound uses the larger of GNU-du logical and allocated
bytes (for example, 15,000,000,000); over-bound state is wiped on reset instead.
An explicit zero bound selects wiped comparisons; it is not a live filesystem quota
or a claim of exclusive physical bytes. `inspectPoolBuckReset` observes sizes only:
its disposition is not reset/removal/READY authority or a substitute for source,
GVS, lease, pin and all-UID guards. Matched per-host tables must compare warm versus
wiped resets. No cache template copying or default adapter activation is authorized.
Successful prewarm drains its fresh slot through the existing native Buck daemon
owner before final admission; kept-active, unreachable or raced results stay HOLD.
An empty discovery is not proof of quiescence: fresh final all-UID evidence is still
mandatory. Warming from GLOBAL is refused before any root, ledger or native I/O.

`readPoolProvenance({ base })` observes an existing ledger through the same canonical
decoder and accounting checks, without initialization, repair, locking or writes.
Absence returns an empty HOLD snapshot; malformed records and non-NotFound read
errors remain fixed, redacted errors, never an empty or repaired pool. Original
schema/filesystem errors and their causes are not exported. `PoolProvenanceObservation`
exports recorded root/id/generation and ready/unclaimed state, not fresh authority.
Optional authoritative v1 `physicalBirth` records boot ID and the existing canonical
root/Git-admin deletion identity chains. `lifecycle` independently retains birth,
claim and retarget operations: exact recorded actor generation, active without an
outcome, or terminal with success/failure. Old records remain readable; missing
physical birth remains HOLD, never implicit adoption or cross-boot recovery.
`requirePoolSlotSnapshot` compares every schema field structurally.
`bindPoolPhysicalBirth` returns a once-only immutable candidate for an untouched
unknown precreation intent (its nonempty `token` is the preparation nonce), with
native Inode leaves at the exact root and immediate bare/worktrees child.
`requirePoolPhysicalBirth` refuses absent or changed root/admin/boot facts. These
pure helpers neither persist nor inspect: callers must prove fresh origin, native
creation, canonical paths, lease, held pins and fresh authenticated holder evidence.
Recorded physical/lifecycle DTO fields use `{ _tag: 'Recorded', value }`; terminal
birth/claim/retarget fields are Recorded only for actual terminal operations.
Owner labels and recorded actors are not authenticated seats or fresh activity;
owner/seat activity and absent legacy facts remain explicitly Missing. Tokens and
nonces are not exported. Every observation is HOLD with `authorizesRemoval: false`;
Hygiene remains the sole remover. Native lifecycle integration and runtime
qualification remain outstanding; this data layer provides no removal capability.

Disposable ignored outputs belong only to fresh reserved UUID physical roots.
`reserveFreshPoolRoot` records that origin; existing, adopted and legacy roots
cannot acquire it implicitly. `markPoolRootAuthored` must finish durably under the
ROOT action fence BEFORE any in-place authoring/promotion writes; it permanently
quarantines that root. Copy-style promotion creates a different canonical root and
does not author the untouched source slot. `requireDisposablePoolRoot` refuses
authored, missing or rebound provenance; fresh Git/GVS/lease/holder proofs are still
required before reset. This is not a general permission to discard ignored files.
The optional ledger field preserves old records as unknown/HOLD; an older writer
that drops it loses eligibility, never restores disposable authority. Read-only
observations remain HOLD, including when this recorded origin is present.

`mr store pool snapshot` emits this exact recorded-metadata projection as one JSON
document on stdout, using the configured `MEGAREPO_STORE` or normal store default.
It neither initializes an absent store nor acquires locks, scans holders, repairs
records, warms roots or authorizes removal. An unavailable/malformed ledger is a
redacted command failure, not an empty pool. A recorded ready/unclaimed flag is
not a claim that a root is qualified, clean, idle or available for execution.

`completePoolUse` records the terminal task outcome without clearing its generation,
claim token, owner or unknown accounting. `beginPoolReset` accepts only that completed
claim; `beginPoolRetarget` accepts an unclaimed READY slot directly, never a fabricated
empty claim. Both retain the old identity and charge, mint a new generation/nonce,
and remain UNKNOWN/HOLD until `finishPoolRetarget` returns a verified-result candidate.
All four functions are pure metadata transitions, not physical execution or publication.
The caller continuously holds ROOT, saves the unknown intent before any reset, and
publishes only after fresh physical birth, Git/history, GVS, leases, every pinned chain
and all-UID proof under the existing verified-commit seam. Authored/promoted, legacy,
rebound or unknown roots refuse; an interrupted intent never becomes READY by recovery.
Task completion itself does not authorize cleaning, eviction or daemon termination.

### Host-local pool service

`mr store pool service --config FILE --socket SOCKET` is the foreground custody
owner. The colocated `mr-pool@.service` template runs it as a real user-service
MainPID, with a private runtime socket and `KillMode=control-group`. Install the
exact branch-built executable at `~/.local/share/mr-pool/bin/mr`, the instance
configuration at `~/.config/mr-pool/INSTANCE.json`, and the normal declared tool
environment at `~/.config/mr-pool/INSTANCE.env`. Set `serviceUnit` to the actual
instance name; startup verifies that systemd identifies this process as its owner.
Stop only that instance to roll back. Retain its roots, barriers and ledger:
restarting deliberately does not adopt custody or free retained capacity.

Configuration binds the canonical store `base`, existing `bare` repository, exact
`commit`, positive slot/byte `limits`, immutable holder `client` and `devenvProvider`,
declared `prewarmTasks`, and nonnegative `buckMaxBytes`. `preparation` is explicit:
`pnpm-gvs` requires the existing exact qualified install tuple; `buck2` requires
an immutable `buck2Provider` and nonempty normal root-owned `prepareTasks`.
Buck-owned roots bind the selected canonical immutable Nix profile and its exact
projection into the real watched capability directory, source/config and raw HEAD
history, not invented GVS paths. They do not enable pnpm materialization.

When configured, `maxIoPsiAvg60` is a strict live ceiling for Linux IO `some avg60`.
Set it to `10` on hosts prioritizing another workload. Unavailable pressure, or a
sample at/above the ceiling, refuses work and interrupts an active request through
its normal scoped finalizers; pressure is sampled every second.

```bash
systemctl --user start mr-pool@INSTANCE.service
mr store pool warm --socket "$XDG_RUNTIME_DIR/mr-pool-INSTANCE/controller.sock"
mr store pool run --socket "$XDG_RUNTIME_DIR/mr-pool-INSTANCE/controller.sock" \
  --id "$slot_id" --tasks "$task_name"
mr store pool reset --socket "$XDG_RUNTIME_DIR/mr-pool-INSTANCE/controller.sock" \
  --id "$slot_id" --mode warm
```

The service serializes requests, owns only roots born in that process, and keeps
ROOT/barrier custody through actual task completion. Preparation, prewarm, claimed
tasks and reset teardown all run in owned systemd scopes bound to the actual
controller service. Each scope is synchronously stopped, including interruption,
before a request can return or publish completion proof.
Reset is same-commit only: dirty, authored, changed-history or unproved roots stay
HOLD. `--mode warm` preserves bounded pool-owned Buck output; `--mode wiped`
uses the existing native Buck owner's exact isolation cleanup, never a recursive
pool remover. Normal owner-scoped teardown finishes before capturing the new cleanup
proof, so task evaluation cannot consume its freshness window. Fresh native
holder/pin/source proofs remain required at every transition. A nonleader FD is
accepted only when the normal paired native producer
emits `leaderFdAlias: true`: live generation-bound `KCMP_FILES` and `KCMP_FILE`
checks, retained OFD identity and a final seal prove it aliases the caller's exact
scoped pin. Unsupported or unproved threads remain HOLD; there is no general
same-process or equal-inode exemption. No default workspace adapter or
root-retirement writer is enabled by these commands.

Successful `run` responses include monotonic `timings.claimMs`, `taskMs`, and
`completionMs`: acquisition (including native proof), actual task execution, and
the drain/completion proof. Compare acquisition with a fresh root prepared under
the same commit, provider and task configuration; report shared store disk
separately rather than attributing it to each root.

CLI alignment register: the pool command adds one row to `mr store --help`.
Its owner-generated help baseline changes stdout prose only; exit status, signal
and existing error behavior remain unchanged.

### Process activity snapshot

An unprivileged store owner cannot read other users' `/proc/<pid>/{cwd,root,fd,maps}`, so the
strict process probe reports `unknown` (and keeps) whenever foreign processes exist. A host can
close that gap with a collector that has full process visibility:

```bash
# Capture only: exact manifest JSON on stdout, no manifest file writes.
mr store activity snapshot --stdout

# Trusted publication: retain the root-controlled directory requirement.
mr store activity snapshot --output /run/megarepo/workspace-activity.json
```

Both destinations emit the same `megarepo.workspace-activity.v2` JSON with producer `mr-process`,
the host epoch, `capturedAt` and `expiresAt` (at most 5 minutes later), `complete`, `errors`,
`processCoverage: "all-uids"`, `processRoots`, `processIdentities`, and one claim with source
`process` per path under the store root referenced by any process cwd, root, open file, or mapped
file. It runs no hooks or external commands. Without full visibility of every process it still
emits the manifest, with `complete: false` and the errors, which consumers treat as `unknown`.
Specify exactly one of `--stdout` or `--output`; `--output` is a normalized absolute file path,
not an output mode, and still publishes atomically with mode 0644.

`--stdout` performs capture only: it does not check publication-directory ownership or grant
trust to the output. A dedicated non-root Linux collector with sufficient `/proc` access
(for example ambient `CAP_SYS_PTRACE` and `CAP_DAC_READ_SEARCH`) can redirect it into its own
private staging directory. A separate root publisher must validate the untrusted capture and
copy it into the root-controlled final location; merely capturing or redirecting it does not
make it admissible. Splitting capture from publication avoids giving the host-PID collector
UID-0 write authority through `/proc/<pid>/root`.

The host owner owns the published file and its directory as root, not writable by the store
owner, but readable by it. Readers retain these ownership checks regardless of capture mode.
The store owner admits it through `gc-config.json` `generatedArtifacts.manifestPath` and
`agentLivenessProducers: ["mr-process"]`. Plan and apply use
the manifest for foreign-process evidence and still inspect owner-UID processes freshly.
An unreadable owner-UID process is covered only when its current PID and kernel start-time
match a `processIdentities` entry in the unexpired root snapshot; the snapshot's full path
claims still apply. A new unreadable process, PID reuse, or missing, expired, foreign-host,
or incomplete manifest keeps every candidate.

Point `MEGAREPO_STORE` at the owner's store so the claims cover that store root.

### Merged worktree worklog teardown

Default `mr store gc` reads worklog disposition from the same strict budgets policy, referenced by
`$MEGAREPO_STORE/.state/gc-config.json`:

```json
{ "buildOutputBudgetsPath": "/etc/megarepo/build-output-budgets.json" }
```

No `buildOutputBudgetsPath`, no `worklog` in the policy, or `"teardown": "retain"` keeps today's
archive → reap lifecycle. A configured but unreadable or invalid policy fails the run. With
`"teardown": "delete"`, a merged worktree is removed together with its worklog instead of archived.
Teardown applies only when the cold classifier archives with reason `merged` (merged PR, grace
windows, live-set veto, lossless floor) and additionally HEAD is reachable from
`origin/<default>`, the worktree is registered once and unlocked, the worklog is untracked, Git
status is clean apart from the worklog, and ignored content outside it is rebuildable output. A
planning-time failed or unknown check falls back to archiving; a check failing under the lock keeps
the worktree. Parked, closed, or unmerged worktrees are never torn down. Under the worktree lock and the owner's deletion lease, the policy is reloaded and must
keep the same SHA-256, the live set is re-checked, and admitted activity must be available and show
no agent, PTY, or non-Buck process claim (unavailable activity keeps with `agent-liveness-unavailable`).
Every teardown check is re-run and the worklog is measured before idle Buck daemons are stopped.
Only the exact discovered Buck daemon/forkserver process lifetimes are deferred from the local
activity scan to shutdown and the strict probe; immutable manifest claims and all other holders
still veto before shutdown, even when they refer to the same path.
The strict cwd/root/fd/maps probe must pass (foreign processes covered by an admitted root
snapshot), and refreshed activity/process claims must still be clear. Linux fd-pinned deletion
removes the worktree and Git prunes its registration; the branch ref is retained. The result reports
`status: "reaped"`, `reason: "merged-worklog-teardown"`, `worklogBytesRemoved` (allocated bytes,
estimated in `--dry-run`), `worklogPolicyPath`, and `worklogPolicySha256`.

### Buck2 daemons at worktree retirement

On Linux, whole-worktree GC stops the current user's idle Buck2 daemons before renaming or
removing the root: cold archive, clean ref-mismatch archive, merged-worklog teardown, legacy
whole-worktree sweep, and their targeted plan applications. The hook runs under the existing
worktree lock (and deletion lease where present), after the path's existing keep checks and
immediately before its process-in-use probe or deletion. The legacy sweep uses the shared
process/activity veto described above as well as its existing protection checks.
It discovers same-UID Buck daemons in `/proc`, using the same path-containment predicate as the
existing probes. Isolation comes from daemon argv; the project
root is its cwd with a trailing `/buck-out/<isolation>` stripped, or the cwd itself when that suffix
is absent (for example a daemon started by LSP may stay at the project root).

`buck2 --isolation-dir <isolation> status` must return the identical PID and daemon ID and an empty
`active_commands` list before `buck2 --isolation-dir <isolation> kill` runs from that project root.
Each command has a 30-second deadline. GC never signals a daemon. Active, mismatched, unreadable,
or unkillable daemons remain and veto removal, including the legacy sweep.
This is not atomic with new Buck commands: a command
can attach between status and kill; the worktree lock/lease only excludes cooperating worktree
activations, not every Buck client.

JSON worktree receipts include `buckDaemonsStopped` (root, daemon ID, PID, isolation, cwd path,
and `freedKiB`: pre-kill RSS + VmSwap of the daemon and its forkserver), even if a later probe or
mutation keeps/fails. Targeted application retains its error contract and includes any stopped
daemon's PID, daemon ID, root and `freedKiB` in the error message.
`buckDaemonsUnreachable` records identity, cwd, memory and reason. `buck2 kill` has no
conditional form: the final status and event-log read is immediately followed by the kill, and a
stop that met another daemon pid or a command's new event log carries `raced` and logs a warning.
A command starting in that sub-second window fails loudly and restarts the daemon. Already
archived roots are report-only (`archived-root`): Buck's address is keyed to the original root,
so GC never tries status or kill from the renamed archive path. Their in-use probe still keeps
held archives. `--dry-run` never invokes the hook. `MEGAREPO_GC_BUCK2_BIN` selects the executable
(default `buck2`); an empty string disables the hook.

Budget/generated-artifact deletion inside a surviving worktree, `mr store fix`, and the separate
idle-daemon reaper are unchanged. Implementation: `src/store/store-buck-daemons.ts`; GC ordering
and receipts: `src/cli/commands/store/mod.ts` and `src/cli/renderers/StoreOutput/schema.ts`.

### Deletion lease

An activity snapshot cannot exclude an activation that starts immediately afterwards. A lease
per canonical owner worktree closes that window for cooperating activators: reclamation holds it
across final classification and deletion, and activation holds it from before its first worktree
write until after it has published its activity. The lease is one file at
`$MEGAREPO_STORE/.state/deletion-leases/<sha256-of-owner-path>.lease`, taken by hard-linking onto
that path — atomic on POSIX, so the loser fails closed instead of proceeding on a stale snapshot.
Every plan-bound deletion takes it, whole worktrees and archive reaps included, since an activation
of the worktree being deleted is exactly what the lease has to exclude.

Reclaiming a dead holder's lease is the only step that can destroy another holder's lease, so it is
serialized by a per-owner recovery lock (`<sha256>.recover`, hardlink-create-only and never itself
recovered) and, inside that lock, may remove only the exact record it proved dead. Without both, two
recoverers of one dead lease can interleave into two believed holders. A crash while holding the
recovery lock blocks only future recovery — plain acquisition and release stay live.

Activation needs no protocol code of its own; wrap it:

```bash
mr store lease --owner-path /path/to/store/worktree -- <activation command>
```

On Linux, descendants of the activation lease holder can create the same owner worktree
without reacquiring its exclusive owner lease. Admission requires the same canonical
store, owner and repository container, and an ancestor PID plus `/proc` process start
time matching the lease record. Nested scopes never change or release the outer lease;
they retain shared container admission, and exclusive container requests fail with
`GitWriterLockError` rather than upgrading. No environment variable or token grants
reentrancy. Missing, unreadable or mismatched ancestry evidence (including platforms
without a process start-time source) falls back to ordinary exclusive acquisition.

A lease is reclaimed only when its record is decodable, names this host, and names a pid that is
provably gone. A foreign host, a live pid, or an unreadable record keeps the lease and refuses the
caller. `mr store lease` propagates the wrapped command's own exit code.

### Live-process veto

The lease only excludes an activation that takes it, and a shell or agent session that was already
sitting inside a worktree announces nothing. On Unix a rename is invisible to a process already in
that directory — its cwd silently follows the inode into `.archive/` — so every destructive
worktree step additionally refuses when a live process has its cwd inside the target, reporting
`kept` with `reason: process-in-use` (a plan-bound application fails instead). Evidence is
`/proc/<pid>/cwd` on Linux and the system `lsof` cwd table on macOS; megarepo's own process and its
children are excluded so a `git` child cannot self-veto. A host without a supported process table,
or a scan that cannot be read, is `unknown` and keeps.

`mr store buck-maintain` currently supports Linux only: its complete holder census needs
process cwd, root, open-file, mapped-file, and lifetime evidence. On Darwin and other
platforms every discovered worktree reports `census-unsupported-platform`, with no output
measurement, cleanup, daemon shutdown, or deletion lease. Decision tests assert this
fail-closed result on Darwin rather than skipping. Native Darwin census support is tracked
in [#1955](https://github.com/overengineeringstudio/effect-utils/issues/1955).

Maintenance candidate selection lazily shares one run-local host daemon census, native
agent/PTY capture, and raw process-reference scans keyed by exact scope and manifest
coverage. Unknown observations remain unknown; per-worktree ignored daemon lifetimes
are applied only after the raw cache. These observations are advisory, not action
authority: before each native action, maintenance recaptures activity, holders and
ownership freshly under the existing deletion lease, retaining the Git, root, seat,
daemon identity and client safety gates. A holder or foreign owner arriving after
output measurement still vetoes maintenance.

## Source-only pool with nondeleting quarantine

`mr store pool plain service --config <owner-only-json> --socket <private-socket>`
serves `allocate`, `claim --id`, `release --id --token`, `refresh`, and `status`
through the same private socket. Install `mr-pool-plain@.service` for a foreground
user-service custodian. A claim returns the real usable path and its release token.
Allocation and claim report separate usable latency; status never exposes tokens.

This mode checks fixed HEAD, raw reflog history, actual source bytes (without Git
filters/index stat shortcuts), exact root/admin identities and allocated source/admin
disk. It never evaluates project tasks or installs dependencies. Untracked/ignored
state, mutable hook policy, changed source or capacity exhaustion retain the tree without cleanup.
Registration uses the same binary's in-process, container-fenced Git writer with a
persistent lock, lazy fetching disabled and `--no-checkout`, never another `mr` on PATH.
A bounded raw-blob materializer copies tree bytes without filters, then fills only
the index. Registration and index-writing Git processes pin the same effective
immutable Nix-store hooks path, preserving mandatory policy rather than disabling hooks.
Only one canonical immutable hooks policy from the normal global config is accepted;
repository, worktree, system, command and included-file overrides are refused.
Read-only Git disables replacement objects and lazy fetching with command flags;
child tools retain the normal PATH and global policy instead of a partial replacement environment.
Configured smudge/process filters or fsmonitor programs are refused.
Qualification compares raw filesystem enumeration and stage-0 index
metadata, not `git status` or working-tree diff/filter programs; unexpected empty
directories are project state too.
Tracked lifecycle files are ordinary source bound to the selected commit's tree;
the pool never invokes branchy teardown or tracked hooks. Untracked files remain refused.
Reservations precede allocation and failed/interrupted roots stay charged. The
authoritative `plain-state-v1.json` is separate from the older prepared-pool ledger;
changing its commit/bare binding is refused rather than silently discarding history.
The durable `plain-initialized-v1` marker makes a missing ledger a refusal, not an
empty pool. Existing pool refs or retirement batches also prevent fresh initialization.
Ready/claimed slots keep an owned persistent Git registration lock, transferred only
to the shared quarantine primitive under the slot action fence. A refused transfer
re-protects the unchanged original root; no forced unlock or cleanup is performed.

Returns use the deployment-supplied shared retirement primitive: reversible whole-root
quarantine, advisory same-UID activity observations, restore on activity, and a genuine
24-hour interval. Explicit `refresh` and the service's 30-second advisory refresh call
only its nonremoving sweep, independently of ledger state so interrupted returns still
receive shared recovery and activity restoration. An unchanged mature tree
can become ready only after a fresh shared `ready` result and explicit NOREPLACE restore;
an activity-triggered restore is retained, never silently reissued. A timestamp alone
does not authorize reuse. There is no complete-census gate, shortened-clock setting,
remove, wipe, retarget or destructive reset operation. All deletion is disabled.

Configuration fixes `mode: \"plain\"`, canonical `base`, `bare`, `repo` (`owner/repo`),
full `commit`, private existing `stateDir`, actual `serviceUnit`, `maxSlots`,
`maxBytes`, per-slot `maxSlotBytes` reservation and `freeFloorBytes`. `quarantine`
supplies immutable full Nix-store paths `python`, `bridge`, `retirementModule`,
`treeHelper`, `guardHelper`, plus its dedicated private `stateDir` equal to
`<pool-stateDir>/retirement`; pool state must be outside the managed store.
The executable package installs the bridge and unit template in `libexec/`.
The unit's private environment file must retain the normal `GIT_CONFIG_GLOBAL`
policy when the interactive shell injects it; user managers do not inherit that shell.
The shared primitive is supplied by the deployment, not copied into this repository.
Its pinned guard must include its pinned lease-helper sibling. Recovery exports and
branchy hook/export preparation remain outside the plain subset.

The colocated Python quarantine integration suite uses the real qualified package
selected by `POOL_RETIREMENT_PACKAGE`; it exercises the internal constructor test-clock,
not a production deadline override. The plain-source Vitest suite and raw-materializer
Python suite use real Git roots and retain normal mandatory policy hooks.

## Testing

Git fixtures use the shared `test-utils/git-fixture.ts` helpers and the noncanonical
`fixture-main` branch when the branch name is incidental. Fixtures that exercise literal
`main` store paths bootstrap a freshly initialized, empty bare upstream with a full
commit-SHA refspec, then fetch and attach upstream tracking. They never push `main` again.
Fixture subprocesses run under the same Git guard as the test runner.

`devenv tasks run test:megarepo` runs the bounded Buck lane and its source integration
complement. Root script adapter contracts run in `genie:buck2:test`, part of the required
`test:run` aggregate, without adding scripts to package or Nix closures. The task waits for
the aggregate's existing megarepo installer before importing the CLI from the root adapter;
the shared test publisher alone does not provide that CLI's workspace dependencies.
This ordering reuses the required megarepo publication rather than adding a second publisher.
The mr receipt contracts in `cli.contract.test.ts` belong to the bounded lane
(`test:buck2:unit`), not the source-only megarepo chain. Receipt fixtures preserve the
runner module's real exports and replace only `runBuckMaintain`.

The standalone lock-sync integration suite belongs to the native source complement:
its real Git fixtures and production `git ls-files` discovery require Git, which is
not a tool in the bounded Buck sandbox. `BUCK.genie.ts` declares this ownership in
the bounded lane's `excludes`; generated `unboundedFiles` schedules the same suite
under `test:megarepo:unbounded`, so `test:megarepo` still executes every test.

Native ownership safety assertions use deterministic subprocess projections on every
host. An additional real-`pty` test skips only when the executable is absent from
`PATH`; other probe failures fail the test. Empty native projections also require PTY
capture: unavailable PTY evidence is unknown, not proof of no owners.

## Incomplete store census

Repository discovery returns `{ repos, complete, unaccounted }`. Each unaccounted
entry is `{ path: string, reason: "depth-limit" }`, identifying the subtree at the
walk boundary. Paths are absolute and realpath-resolved, using the same canonical
store base as known repository/candidate paths. Discovery continues elsewhere.

Store `ls`, `status`, `fetch`, `fix`, and GC JSON reports expose `complete` and
`unaccounted` at the top level. GC dry-runs still produce reports when `complete`
is false; human-readable reports list each unaccounted path and reason. The
`megarepo.build-output-budget-plan.v3` literal is unchanged, with additive
top-level `complete: boolean` and `unaccounted` fields. Unknown bytes never
enter the known candidate inventory or reclaimable-byte accounting.
Enumeration warnings go to stderr, preserving one valid JSON document on stdout
even when the census is incomplete.
Expanded Git worktree registrations that overlap an unaccounted boundary in
either direction are excluded from candidate scanning and accounting too.

Mutating GC and budget candidate application refuse an incomplete census before
deletion. Budget application repeats this check under its deletion leases and
before removal. No unaccounted subtree, or its ancestor, is reclaimed.

## Documentation

- [Getting Started](docs/getting-started.md)
- [Commands Reference](docs/commands.md)
- [Workflows](docs/workflows.md)
- [Specification](docs/spec.md)
