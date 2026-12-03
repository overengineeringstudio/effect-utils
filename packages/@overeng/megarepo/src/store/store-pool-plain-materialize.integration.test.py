"""Real plumbing fixtures; run explicitly with the packaged Python interpreter.

Preserves the machine's existing immutable mandatory policy, including managed
GIT_CONFIG_GLOBAL; missing policy is a failure, never a skipped qualification.
"""
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
import uuid


HELPER = Path(__file__).with_name('store-pool-plain-materialize.py')
SPEC = importlib.util.spec_from_file_location('plain_materialize', HELPER)
MATERIALIZER = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MATERIALIZER)


class MaterializationTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.env = MATERIALIZER.git_environment()
        cls.env.update(GIT_NO_LAZY_FETCH='1', GIT_NO_REPLACE_OBJECTS='1',
                       GIT_TERMINAL_PROMPT='0', GIT_AUTHOR_NAME='Fixture',
                       GIT_AUTHOR_EMAIL='fixture@example.invalid',
                       GIT_COMMITTER_NAME='Fixture',
                       GIT_COMMITTER_EMAIL='fixture@example.invalid')
        result = subprocess.run(['git', 'config', '--path', '--get', 'core.hooksPath'],
                                cwd='/', env=cls.env, capture_output=True)
        cls.hooks = os.fsdecode(result.stdout).rstrip('\n')
        MATERIALIZER.immutable_hooks(cls.hooks)

    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix='plain-materialize-fixture-')
        self.addCleanup(self.temporary.cleanup)
        self.base = Path(self.temporary.name).resolve()
        self.bare = self.base / 'repo.git'
        self.root = self.base / 'slot'
        self.identifier = str(uuid.uuid4())
        self.git('init', '--bare', str(self.bare), cwd=self.base)
        # Inherit the actual mandatory global policy; never add a local override.

    def git(self, *args, data=None, cwd=None):
        result = subprocess.run(['git', '-C', str(cwd or self.bare), *args],
                                input=data, env=self.env, stdout=subprocess.PIPE,
                                stderr=subprocess.PIPE, check=True)
        return result.stdout.rstrip(b'\n')

    def blob(self, content):
        return self.git('hash-object', '-w', '--stdin', data=content)

    def tree(self, entries):
        return self.git('mktree', '-z', data=b''.join(
            mode + b' ' + kind + b' ' + oid + b'\t' + name + b'\0'
            for mode, kind, oid, name in entries))

    def register(self, tree):
        self.commit = os.fsdecode(self.git('commit-tree', os.fsdecode(tree),
                                          data=b'fixture\n'))
        self.git('update-ref', 'refs/heads/fixture', self.commit)
        self.git('worktree', 'add', '--no-checkout', '--lock',
                 '--reason', 'mr-pool-plain:' + self.identifier,
                 '-b', 'mr-pool/plain/' + self.identifier, str(self.root), self.commit)
        self.admin = Path(os.fsdecode(self.git('rev-parse', '--absolute-git-dir', cwd=self.root)))

    def run_helper(self, cap=1024 * 1024):
        return subprocess.run([sys.executable, '-I', '-B', str(HELPER),
                               '--root', str(self.root), '--bare', str(self.bare),
                               '--commit', self.commit, '--hooks-path', self.hooks,
                               '--max-bytes', str(cap)], env=self.env,
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE)

    def test_exact_raw_bytes_modes_symlinks_and_real_index(self):
        raw = b'raw\r\n\x00bytes\xff\n'
        executable = b'#!/bin/sh\nexit 99\n'
        link = b'nested/data'
        nested = self.tree([(b'100644', b'blob', self.blob(raw), b'data')])
        attributes = b'* filter=fixture\n'
        tree = self.tree([
            (b'100644', b'blob', self.blob(attributes), b'.gitattributes'),
            (b'100755', b'blob', self.blob(executable), b'program'),
            (b'120000', b'blob', self.blob(link), b'link'),
            (b'040000', b'tree', nested, b'nested'),
            (b'100644', b'blob', self.blob(b''), b'empty'),
            (b'100644', b'blob', self.blob(b'odd'), b'line\n\t\xff'),
        ])
        self.register(tree)
        sentinel = self.base / 'filter-ran'
        self.git('config', 'filter.fixture.smudge', 'touch ' + str(sentinel))
        self.git('config', 'filter.fixture.clean', 'touch ' + str(sentinel))
        result = self.run_helper()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout),
                         dict(bytes=len(raw) + len(executable) + len(link) + len(attributes) + 3,
                              files=6))
        self.assertEqual((self.root / 'nested/data').read_bytes(), raw)
        self.assertEqual((self.root / 'program').stat().st_mode & 0o777, 0o755)
        self.assertEqual((self.root / 'nested/data').stat().st_mode & 0o777, 0o644)
        self.assertEqual(os.readlink(os.fsencode(self.root / 'link')), link)
        self.assertEqual((self.root / 'empty').read_bytes(), b'')
        self.assertEqual(Path(os.fsdecode(os.fsencode(self.root) + b'/line\n\t\xff')).read_bytes(), b'odd')
        self.assertFalse(sentinel.exists())
        expected = self.git('ls-tree', '-rz', '--full-tree', self.commit)
        actual = self.git('ls-files', '--stage', '-z', cwd=self.root)
        expected_rows = []
        for row in expected.split(b'\0'):
            if row:
                header, name = row.split(b'\t', 1)
                mode, _, oid = header.split(b' ')
                expected_rows.append(mode + b' ' + oid + b' 0\t' + name)
        self.assertEqual(actual.split(b'\0'), b'\0'.join(expected_rows).split(b'\0') + [b''])
        self.assertTrue((self.admin / 'locked').is_file())

    def test_cap_failure_retains_partial_files_and_lock(self):
        self.register(self.tree([
            (b'100644', b'blob', self.blob(b'a'), b'a'),
            (b'100644', b'blob', self.blob(b'too large'), b'b'),
        ]))
        result = self.run_helper(cap=1)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual((self.root / 'a').read_bytes(), b'a')
        self.assertFalse((self.root / 'b').exists())
        self.assertTrue((self.admin / 'locked').is_file())
        self.assertTrue((self.root / '.git').is_file())

    def test_existing_paths_are_not_overwritten(self):
        self.register(self.tree([(b'100644', b'blob', self.blob(b'new'), b'file')]))
        (self.root / 'file').write_bytes(b'old')
        self.assertNotEqual(self.run_helper().returncode, 0)
        self.assertEqual((self.root / 'file').read_bytes(), b'old')
        self.assertTrue((self.admin / 'locked').is_file())

    def test_wrong_owned_lock_reason_refused_before_materialization(self):
        self.register(self.tree([(b'100644', b'blob', self.blob(b'new'), b'file')]))
        (self.admin / 'locked').write_bytes(b'unrelated-owner\n')
        self.assertNotEqual(self.run_helper().returncode, 0)
        self.assertFalse((self.root / 'file').exists())
        self.assertEqual((self.admin / 'locked').read_bytes(), b'unrelated-owner\n')

    def test_submodule_refused_before_materialization(self):
        empty = self.tree([])
        target = self.git('commit-tree', os.fsdecode(empty), data=b'target\n')
        self.register(self.tree([(b'160000', b'commit', target, b'submodule')]))
        self.assertNotEqual(self.run_helper().returncode, 0)
        self.assertEqual(os.listdir(self.root), ['.git'])
        self.assertTrue((self.admin / 'locked').is_file())

    def test_symlink_directory_cannot_escape_root(self):
        nested = self.tree([(b'100644', b'blob', self.blob(b'new'), b'file')])
        self.register(self.tree([(b'040000', b'tree', nested, b'nested')]))
        outside = self.base / 'outside'
        outside.mkdir()
        (self.root / 'nested').symlink_to(outside, target_is_directory=True)
        self.assertNotEqual(self.run_helper().returncode, 0)
        self.assertFalse((outside / 'file').exists())
        self.assertTrue((self.root / 'nested').is_symlink())

    def test_mutable_hooks_argument_refused_without_changing_policy(self):
        self.register(self.tree([(b'100644', b'blob', self.blob(b'new'), b'file')]))
        mutable = self.base / 'mutable-hooks'
        mutable.mkdir()
        result = subprocess.run([sys.executable, '-I', '-B', str(HELPER),
                                 '--root', str(self.root), '--bare', str(self.bare),
                                 '--commit', self.commit, '--hooks-path', str(mutable),
                                 '--max-bytes', '1024'], env=self.env,
                                stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse((self.root / 'file').exists())
        self.assertEqual(os.fsdecode(self.git('config', '--get', 'core.hooksPath')), self.hooks)


    def refuse_repository_scope(self, scope):
        self.register(self.tree([(b'100644', b'blob', self.blob(b'new'), b'file')]))
        sentinel = self.base / 'repository-hook-ran'
        hook = self.bare / 'hooks' / 'reference-transaction'
        hook.write_text('#!/bin/sh\ntouch "' + str(sentinel) + '"\n')
        hook.chmod(0o755)
        if scope == 'worktree':
            self.git('config', 'extensions.worktreeConfig', 'true')
        self.git('config', '--' + scope, 'core.hooksPath', self.hooks, cwd=self.root)
        self.assertNotEqual(self.run_helper().returncode, 0)
        self.assertFalse(sentinel.exists())
        self.assertFalse((self.root / 'file').exists())
        self.assertTrue((self.admin / 'locked').is_file())

    def test_local_immutable_policy_refused_without_running_repository_hook(self):
        self.refuse_repository_scope('local')

    def test_worktree_immutable_policy_refused_without_running_repository_hook(self):
        self.refuse_repository_scope('worktree')

if __name__ == '__main__':
    unittest.main()
