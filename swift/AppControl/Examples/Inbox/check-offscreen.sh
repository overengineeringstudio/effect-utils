#!/usr/bin/env bash
# Drives the offscreen InboxRenderCheck through the real broker with the external TS CLI.
# Phases hand off through marker files in $evidence; see RenderCheck.swift for the renderer side.
set -euo pipefail
app=$(cd "$(dirname "$0")" && pwd)
root=${1:?Pass the installed TypeScript broker package root}
evidence="$app/../../tmp/offscreen"
state="$evidence/broker.json"
markers=(render.archived-ready render.archived-captured render.warm-ready render.warm-captured
         render.optimistic-receipt render.optimistic-captured render.settled)
clear_markers() { local marker; for marker in "${markers[@]}"; do rm -f -- "$evidence/$marker"; done; }
mkdir -p "$evidence"
rm -f -- "$evidence"/render-*.png "$evidence"/render-*.json
clear_markers
broker=
renderer=
cleanup() {
    local result=$?
    trap - EXIT
    test -z "$renderer" || kill "$renderer" 2>/dev/null || true
    test -z "$broker" || kill "$broker" 2>/dev/null || true
    test -z "$renderer" || wait "$renderer" 2>/dev/null || true
    test -z "$broker" || wait "$broker" 2>/dev/null || true
    clear_markers
    exit "$result"
}
trap cleanup EXIT
bun "$root/src/cli.ts" broker --port 0 --state "$state" > "$evidence/broker.log" 2>&1 &
broker=$!
ready=0
for _ in $(seq 1 100); do
    if bun "$root/src/cli.ts" --state "$state" ls >/dev/null 2>&1; then ready=1; break; fi
    sleep 0.1
done
test "$ready" = 1 || { cat "$evidence/broker.log"; exit 1; }
APPCTL_STATE="$state" APPCTL_INSTANCE=swift-offscreen APPCTL_BUILD_ID=swift-example \
    timeout -k 5 90 "$app/.build/debug/InboxRenderCheck" "$evidence" > "$evidence/render.txt" 2>&1 &
renderer=$!
call() {
    bun "$root/src/cli.ts" --json --state "$state" --app inbox --instance swift-offscreen "$@"
}
# Waits for a renderer marker; fails fast with its log if the renderer exits first.
await_marker() {
    for _ in $(seq 1 400); do
        test -e "$evidence/$1" && return 0
        if ! kill -0 "$renderer" 2>/dev/null; then cat "$evidence/render.txt"; exit 1; fi
        sleep 0.1
    done
    cat "$evidence/render.txt"
    printf 'renderer marker %s never appeared\n' "$1" >&2
    exit 1
}
# check FILE JS-EXPRESSION MESSAGE: `p` is the parsed receipt, `q` an optional second receipt.
check() {
    bun -e 'const [f,e,m,g]=process.argv.slice(1); const p=await Bun.file(f).json(); const q=g?await Bun.file(g).json():undefined; if(!eval(e))throw Error(m)' "$@"
}
ready=0
for _ in $(seq 1 100); do
    if test -s "$evidence/render-initial.png" && call query counts >/dev/null 2>&1; then ready=1; break; fi
    if ! kill -0 "$renderer" 2>/dev/null; then cat "$evidence/render.txt"; exit 1; fi
    sleep 0.1
done
test "$ready" = 1 || { cat "$evidence/render.txt"; exit 1; }

# Phase 1: seeded detail-archive bug on work-01; idle settles the detail fetch the selection starts.
call invoke open '{"id":"work-01"}' > "$evidence/render-open.json"
call invoke markUnread '{"id":"work-01"}' > "$evidence/render-mark-unread.json"
call invoke archive '{"id":"work-01","from":"detail"}' > "$evidence/render-archive.json"
call invoke setTheme '{"theme":"dark"}' > "$evidence/render-theme.json"
call query detailView '{"id":"work-01"}' > /dev/null
call idle > "$evidence/render-archived-idle.json"
touch "$evidence/render.archived-ready"
await_marker render.archived-captured

# Phase 2: select work-03 and warm its projected detail.
call invoke open '{"id":"work-03"}' > "$evidence/render-open-work-03.json"
call query detailView '{"id":"work-03"}' > /dev/null
call idle > "$evidence/render-warm-idle.json"
call query detailView '{"id":"work-03"}' > "$evidence/render-detail-warm.json"
check "$evidence/render-detail-warm.json" 'p.value._tag==="Success" && p.value.value.starred===false && p.revision===q.revision' \
    "warm detailView is not Success/false at the idle revision" "$evidence/render-warm-idle.json"
touch "$evidence/render.warm-ready"
await_marker render.warm-captured

# Phase 3: remote optimistic star; the renderer samples MainActor state while the task is pending.
call invoke starRemote '{"id":"work-03","starred":true}' --return-queries stars > "$evidence/render-optimistic.json"
check "$evidence/render-optimistic.json" 'p.queries.find(q=>q.name==="stars").value["work-03"]===true' "optimistic star missing"
touch "$evidence/render.optimistic-receipt"
await_marker render.optimistic-captured

# Phase 4: rejection settles; detailView rolls back at the idle revision while raw itemDetail stays diagnostic.
call idle --return-queries stars > "$evidence/render-idle.json"
check "$evidence/render-idle.json" 'p.queries.find(q=>q.name==="stars").value["work-03"]===false && p.tasks.some(t=>t.name==="starRemote" && t.status==="failed" && t.error.tag==="RemoteRejected")' \
    "rollback or retained task missing"
call query detailView '{"id":"work-03"}' > "$evidence/render-detail-after.json"
check "$evidence/render-detail-after.json" 'p.value._tag==="Success" && p.value.value.starred===false && p.revision===q.revision' \
    "detailView did not roll back at the idle revision" "$evidence/render-idle.json"
call query itemDetail '{"id":"work-03"}' > "$evidence/render-item-detail-after.json"
touch "$evidence/render.settled"
status=0
wait "$renderer" || status=$?
renderer=
cat "$evidence/render.txt"
test "$status" = 0
