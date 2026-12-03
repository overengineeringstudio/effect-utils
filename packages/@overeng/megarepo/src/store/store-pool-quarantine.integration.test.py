"""Run with POOL_RETIREMENT_PACKAGE pointing at the qualified immutable package.

Uses the actual shared primitive, real Git, procfs and renameat2. Only the shared
Retirement constructor's existing internal test clock is injected; the production
bridge accepts no clock, deadline or quarantine-duration override.
"""
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import unittest
import importlib.util


def load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


bridge = load('pool_quarantine_bridge_test', Path(__file__).with_name('store-pool-quarantine.py'))


class PoolQuarantineIntegration(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        root = Path(os.environ['POOL_RETIREMENT_PACKAGE']) / 'libexec'
        cls.retirement = load('pool_test_retirement', root / 'reclaim-retirement.py')
        cls.tree = load('pool_test_tree', root / 'tree-removal.py')
        cls.guard = load('pool_test_guard', root / 'reclaim-worktree-guard.py')

    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix='pool-quarantine-integration-')
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name).resolve()
        # Managed-root custody state cannot live anywhere inside .megarepo.
        # Keep source fixtures scoped to TMPDIR, but state in an external XDG scope.
        state_parent = Path(os.environ.get('XDG_STATE_HOME', Path.home() / '.local/state'))
        state_parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        self.state = tempfile.TemporaryDirectory(prefix='megarepo-pool-retirement-', dir=state_parent)
        self.addCleanup(self.state.cleanup)
        self.repo = self.root / 'repo'
        self.slot = self.root / 'slot'
        self.git('init', '-b', 'main', str(self.repo), cwd=self.root)
        tree = subprocess.check_output(['git', 'mktree'], cwd=self.repo, input='',
                                       stderr=subprocess.PIPE, text=True).strip()
        head = self.git('-c', 'user.name=Pool Fixture', '-c', 'user.email=fixture@example.com',
                        'commit-tree', tree, '-m', 'fixture')
        self.git('update-ref', 'refs/heads/main', head)
        self.git('worktree', 'add', '--detach', str(self.slot), 'HEAD')
        self.now = time.time() + 1
        self.engine = bridge.make_engine(self.retirement, self.tree, self.guard,
                                         Path(self.state.name), clock=lambda: self.now)
        metadata = self.slot.stat()
        self.request = dict(operation='quarantine', root=dict(
            path=str(self.slot), common=str(self.repo / '.git'),
            gitDir=self.git('-C', str(self.slot), 'rev-parse', '--absolute-git-dir'),
            branch=None, head=self.git('rev-parse', 'HEAD'),
            expectedIdentity=dict(dev=str(metadata.st_dev), ino=str(metadata.st_ino)),
            selectedAt=self.now))
        self.original_identity = (metadata.st_dev, metadata.st_ino)

    def git(self, *args, cwd=None):
        return subprocess.check_output(['git', *args], cwd=cwd or self.repo,
                                       stderr=subprocess.PIPE, text=True).strip()

    def claim(self):
        result = bridge.dispatch(self.engine, self.request)
        self.assertFalse(self.slot.exists())
        self.assertEqual(Path(result['custodyPath']).parent.stat().st_mode & 0o777, 0)
        self.assertTrue(Path(self.request['root']['gitDir'], 'locked').is_file())
        self.assertEqual(result['dueAt'] - result['claimedAt'], 24 * 60 * 60)
        return result

    def assert_restored(self):
        metadata = self.slot.stat()
        self.assertEqual((metadata.st_dev, metadata.st_ino), self.original_identity)
        self.assertFalse(Path(self.request['root']['gitDir'], 'locked').exists())
        self.assertEqual(self.git('-C', str(self.slot), 'rev-parse', 'HEAD'), self.request['root']['head'])

    def test_deadline_requires_fresh_ready_then_reclaims_by_restore(self):
        claim = self.claim()
        self.now = claim['dueAt'] - 0.001
        before = bridge.dispatch(self.engine, dict(operation='reclaim', target=claim['candidate']))
        self.assertEqual(before['results'][0]['action'], 'waiting')
        self.assertFalse(self.slot.exists())
        self.now = claim['dueAt']
        inspected = bridge.dispatch(self.engine, dict(operation='inspect', target=claim['candidate']))
        self.assertEqual(inspected['activity'][0]['action'], 'ready')
        self.assertFalse(self.slot.exists())
        result = bridge.dispatch(self.engine, dict(operation='reclaim', target=claim['candidate']))
        self.assertEqual(result['results'][0]['action'], 'restored')
        self.assert_restored()
        self.assertFalse(Path(claim['custodyPath']).exists())

    def test_explicit_early_restore_and_noreplace_collision(self):
        claim = self.claim()
        self.slot.mkdir()
        marker = self.slot / 'new-owner'
        marker.write_text('preserve')
        result = bridge.dispatch(self.engine, dict(operation='restore', target=claim['candidate']))
        self.assertEqual(result['results'][0]['action'], 'held')
        self.assertEqual(marker.read_text(), 'preserve')
        self.assertEqual(Path(claim['custodyPath']).parent.stat().st_mode & 0o777, 0)
        marker.unlink()
        self.slot.rmdir()
        result = bridge.dispatch(self.engine, dict(operation='restore', target=claim['candidate']))
        self.assertEqual(result['results'][0]['action'], 'restored')
        self.assert_restored()

    def test_admin_activity_automatically_restores_even_before_deadline(self):
        claim = self.claim()
        head = Path(self.request['root']['gitDir'], 'HEAD')
        head.write_text(head.read_text())
        result = bridge.dispatch(self.engine, dict(operation='inspect', target=claim['candidate']))
        self.assertEqual(result['activity'][0]['action'], 'restored')
        self.assert_restored()

    def test_same_uid_holder_automatically_restores(self):
        # A caller-held descriptor is not a shared-engine exemption after it
        # enters another process. Keep a real fd across rename, never open the fence.
        fd = os.open(self.slot, os.O_RDONLY | os.O_DIRECTORY)
        self.addCleanup(os.close, fd)
        claim = self.claim()
        holder = subprocess.Popen([sys.executable, '-I', '-c',
            'import ctypes,sys; ctypes.CDLL(None).prctl(4,1,0,0,0); '
            'print("ready", flush=True); sys.stdin.buffer.read(1)'],
            pass_fds=(fd,), stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        try:
            self.assertEqual(holder.stdout.readline().strip(), 'ready')
            result = bridge.dispatch(self.engine, dict(operation='inspect', target=claim['candidate']))
            self.assertEqual(result['activity'][0]['action'], 'restored')
            self.assert_restored()
        finally:
            holder.communicate('x', timeout=10)

    def test_stale_identity_and_head_evidence_refuse_without_moving_root(self):
        self.request['root']['head'] = '0' * 40
        with self.assertRaises(ValueError):
            bridge.dispatch(self.engine, self.request)
        self.assertTrue(self.slot.is_dir())
        self.request['root']['head'] = self.git('rev-parse', 'HEAD')
        self.request['root']['expectedIdentity']['ino'] = '1'
        with self.assertRaises(self.retirement.Refuse):
            bridge.dispatch(self.engine, self.request)
        self.assertTrue(self.slot.is_dir())

    def test_production_loader_refuses_mutable_modules(self):
        with self.assertRaises(ValueError):
            bridge.immutable_file(str(Path(__file__).resolve()))

    def test_shared_tree_and_transaction_removal_capabilities_are_denied(self):
        with self.assertRaises(self.retirement.Refuse):
            self.engine.tree.operate('delete', str(self.root), self.slot.name)
        self.assertTrue(self.slot.is_dir())
        claim = self.claim()
        observed = bridge.inspect(self.engine, claim['candidate'])['candidates'][0]
        batch = self.retirement.Batch(self.engine.state, observed['batch'])
        view = batch.project()[0][claim['candidate']]
        with self.engine._open(view['journal_path'], self.engine._record(batch, claim['candidate'])) as tx:
            retained = tx.inventory_digest
            with self.assertRaises(self.retirement.Refuse):
                tx.remove()
            self.assertEqual(tx.inventory_digest, retained)
            self.assertEqual(tx.identity, self.original_identity)
        # Custody's parent is intentionally 0000, so pathname is_dir cannot prove
        # retention from outside the transaction. Reopening/restoring proves it.
        self.assertEqual(Path(claim['custodyPath']).parent.stat().st_mode & 0o777, 0)
        self.assertFalse(self.slot.exists())
        bridge.dispatch(self.engine, dict(operation='restore', target=claim['candidate']))
        self.assert_restored()


if __name__ == '__main__':
    unittest.main()
