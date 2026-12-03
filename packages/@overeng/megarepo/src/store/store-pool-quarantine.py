"""WorktreePool adapter to shared Retirement; no deletion capability."""
import argparse
import importlib.util
from contextlib import contextmanager
import json
import math
import os
from pathlib import Path
import re
import sys


IMMUTABLE = re.compile(r'^/nix/store/[0-9abcdfghijklmnpqrsvwxyz]{32}-[^/]+(?:/[^/]+)*$')


def load_module(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    if spec is None or spec.loader is None:
        raise ValueError('module-unloadable')
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


def immutable_file(path):
    if not IMMUTABLE.fullmatch(path) or not Path(path).is_file():
        raise ValueError('immutable-module-required')
    # Symlinks within a pinned closure are fine; mutable indirection is not.
    if not IMMUTABLE.fullmatch(os.path.realpath(path)):
        raise ValueError('mutable-module-target')
    return path


def make_engine(retirement, tree, guard, state_dir, **internal_test_options):
    # Refuse incompatible shared APIs rather than silently losing this second
    # deletion barrier when a separately pinned implementation changes.
    if not all(callable(getattr(retirement.Retirement, name, None))
               for name in ('_remove', '_admin_cleanup')):
        raise retirement.Refuse('pool-retirement-api-incompatible')

    class NonDeletingTransaction:
        def __init__(self, transaction):
            self.transaction = transaction

        def __getattr__(self, name):
            if name not in {'inventory_digest', 'claimed_inventory_digest', 'latest_mtime',
                            'journal_path', 'path', 'identity', 'state', 'restorable', 'restore'}:
                raise retirement.Refuse('pool-deletion-disabled')
            return getattr(self.transaction, name)

    @contextmanager
    def transaction(factory, *args, **kwargs):
        with factory(*args, **kwargs) as opened:
            yield NonDeletingTransaction(opened)

    class NonDeletingTree:
        def __getattr__(self, name):
            if name in {'UnsafeTree', 'QuarantineBusy', 'QuarantineTerminal', 'QuarantineHeld'}:
                return getattr(tree, name)
            raise retirement.Refuse('pool-deletion-disabled')

        def quarantine(self, *args, **kwargs):
            return transaction(tree.quarantine, *args, **kwargs)

        def resume_quarantine(self, *args, **kwargs):
            return transaction(tree.resume_quarantine, *args, **kwargs)

    class NonDeletingRetirement(retirement.Retirement):
        def _remove(self, *args, **kwargs):
            raise retirement.Refuse('pool-deletion-disabled')

        def _admin_cleanup(self, *args, **kwargs):
            raise retirement.Refuse('pool-deletion-disabled')

        Git = retirement.Git

    return NonDeletingRetirement(state_dir, tree=NonDeletingTree(), guard=guard,
                                 allowed_kinds={'worktree-root'}, **internal_test_options)


def activity_rows(report):
    return [row for rows in report['batches'].values() for row in rows]


def target_batches(engine, target):
    # status validates target syntax/existence without feeding arbitrary paths to Batch.
    status = engine.status(target)
    return [batch['batch'] for batch in status['batches']]


def inspect(engine, target=None):
    activity = activity_rows(engine.sweep(target_batches(engine, target), remove=False))
    candidates = []
    for batch in engine.status(target)['batches']:
        for view in batch['candidates']:
            row = dict(batch=batch['batch'], candidate=view['candidate'], path=view['source_path'],
                       state=view['state'])
            for source, dest in [('claimed_at', 'claimedAt'), ('due_at', 'dueAt'),
                                 ('custody_path', 'custodyPath')]:
                if view.get(source) is not None:
                    row[dest] = view[source]
            candidates.append(row)
    return dict(candidates=candidates, activity=[adapt_activity(row) for row in activity])


def adapt_activity(row):
    result = {key: row[key] for key in ('candidate', 'action', 'reason') if row.get(key) is not None}
    if row.get('due_at') is not None:
        result['dueAt'] = row['due_at']
    return result


def dispatch(engine, request):
    operation = request['operation']
    if operation == 'quarantine':
        root = request['root']
        selected_at = root['selectedAt']
        if not isinstance(selected_at, (int, float)) or not math.isfinite(selected_at) \
                or selected_at <= 0 or selected_at > engine.clock():
            raise ValueError('selection-time-invalid')
        for key in ('path', 'common', 'gitDir'):
            path = root[key]
            if not isinstance(path, str) or not os.path.isabs(path) \
                    or os.path.realpath(path) != path:
                raise ValueError('root-path-invalid')
        git = engine.Git(worktree=root['path'])
        if (git.text('rev-parse', '--path-format=absolute', '--git-common-dir') != root['common']
                or git.text('rev-parse', '--absolute-git-dir') != root['gitDir']
                or git.text('rev-parse', '--verify', 'HEAD') != root['head']
                or git.text('symbolic-ref', '-q', '--short', 'HEAD', ok=(0, 1))
                != (root['branch'] or '')):
            raise ValueError('git-evidence-changed')
        evidence = dict(common=root['common'], git_dir=root['gitDir'], branch=root['branch'],
                        head=root['head'], expected_identity=[int(root['expectedIdentity']['dev']),
                        int(root['expectedIdentity']['ino'])], selected_at=selected_at)
        result = engine.claim_whole_root(root['path'], kind='worktree-root',
                                        reclaim_class='plain-worktree-pool', evidence=evidence,
                                        origin='megarepo-worktree-pool')
        return dict(batch=result['batch'], candidate=result['candidate'],
                    claimedAt=result['claimed_at'], dueAt=result['earliest_removal_at'],
                    custodyPath=result['custody_path'])
    if operation == 'inspect':
        return inspect(engine, request.get('target'))
    if operation == 'restore':
        return dict(results=[adapt_activity(row) for row in engine.restore(request['target'])['results']])
    if operation == 'reclaim':
        target = request['target']
        report = inspect(engine, target)
        selected = {row['candidate'] for row in report['candidates']}
        results = []
        for row in report['activity']:
            if row['candidate'] not in selected:
                continue
            if row['action'] == 'ready':
                results.extend(adapt_activity(item) for item in engine.restore(row['candidate'])['results'])
            else:
                results.append(row)
        return dict(results=results)
    raise ValueError('operation-invalid')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--retirement-module', required=True)
    parser.add_argument('--tree-helper', required=True)
    parser.add_argument('--guard-helper', required=True)
    parser.add_argument('--state-dir', required=True)
    args = parser.parse_args()
    try:
        immutable_file(sys.executable)
        immutable_file(str(Path(__file__).absolute()))
        # The shared guard's source fallback is not an allowed production import.
        immutable_file(str(Path(args.guard_helper).with_name('gate-worktree-lease.py')))
        retirement = load_module('pool_shared_retirement', immutable_file(args.retirement_module))
        tree = load_module('pool_shared_tree', immutable_file(args.tree_helper))
        guard = load_module('pool_shared_guard', immutable_file(args.guard_helper))
        engine = make_engine(retirement, tree, guard, args.state_dir)
        data = sys.stdin.buffer.read(1024 * 1024 + 1)
        if len(data) > 1024 * 1024:
            raise ValueError('request-too-large')
        result = dispatch(engine, json.loads(data))
        print(json.dumps(dict(version=1, ok=True, result=result), allow_nan=False))
    except Exception as error:
        print(json.dumps(dict(version=1, ok=False,
                              reason=getattr(error, 'reason', type(error).__name__),
                              detail=str(error))))
        return 1
    return 0


if __name__ == '__main__':
    sys.exit(main())
