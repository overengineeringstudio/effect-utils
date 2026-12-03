#!/usr/bin/env python3
"""Populate a locked plain slot from object bytes, never Git checkout machinery.

Failures deliberately retain the registration, lock, index and partial files.
The caller registers through normal fences, then holds its slot action fence and
persistent Git registration lock during materialization.
"""
import argparse
import json
import os
import re
import stat
import subprocess
import sys


IMMUTABLE = re.compile(r'/nix/store/[0-9abcdfghijklmnpqrsvwxyz]{32}-[^/]+(?:/[^/]+)*')
COMMIT = re.compile(r'[0-9a-f]{40}(?:[0-9a-f]{24})?')
BRANCH = re.compile(r'refs/heads/mr-pool/plain/([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})')
DIRECTORY = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC
CHUNK = 64 * 1024


class Refuse(Exception):
    pass


def require(condition, reason):
    if not condition:
        raise Refuse(reason)


def canonical_directory(path):
    require(os.path.isabs(path) and os.path.realpath(path) == path,
            'noncanonical-directory')
    fd = os.open(path, DIRECTORY)
    require(stat.S_ISDIR(os.fstat(fd).st_mode), 'directory-required')
    return fd


def immutable_hooks(path):
    require(IMMUTABLE.fullmatch(path) is not None
            and os.path.realpath(path) == path
            and os.path.isdir(path), 'immutable-hooks-required')


def git_environment():
    # Strip repository routing, not mandatory policy/signing configuration.
    # Managed seats supply their real policy through GIT_CONFIG_GLOBAL.
    routing = {'GIT_DIR', 'GIT_COMMON_DIR', 'GIT_WORK_TREE', 'GIT_INDEX_FILE',
               'GIT_OBJECT_DIRECTORY', 'GIT_ALTERNATE_OBJECT_DIRECTORIES',
               'GIT_NAMESPACE', 'GIT_CONFIG'}
    return {key: value for key, value in os.environ.items() if key not in routing}


class Git:
    def __init__(self, root, hooks):
        self.root = root
        self.hooks = hooks
        # A caller's repository selection must not escape the registered root,
        # while its actual mandatory configuration must remain effective.
        self.env = git_environment()
        self.env.update(GIT_NO_LAZY_FETCH='1', GIT_NO_REPLACE_OBJECTS='1',
                        GIT_OPTIONAL_LOCKS='0', GIT_TERMINAL_PROMPT='0')

    def command(self, *args, pinned=False):
        return ['git', '--no-optional-locks', '--no-replace-objects', '-C', self.root,
                *(['-c', 'core.hooksPath=' + self.hooks, '-c', 'core.fsmonitor=false',
                   '-c', 'core.untrackedCache=false'] if pinned else []), *args]

    def read(self, *args):
        result = subprocess.run(self.command(*args), env=self.env,
                                stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        require(result.returncode == 0, 'git-metadata-read-failed')
        return result.stdout

    def text(self, *args):
        return os.fsdecode(self.read(*args)).rstrip('\n')


def read_owned(directory, name):
    fd = os.open(name, os.O_RDONLY | os.O_NOFOLLOW | os.O_CLOEXEC, dir_fd=directory)
    try:
        info = os.fstat(fd)
        require(stat.S_ISREG(info.st_mode) and info.st_uid == os.geteuid()
                and info.st_size <= 16384, 'registration-file-not-owned')
        with os.fdopen(fd, 'rb', closefd=False) as stream:
            return stream.read(16385)
    finally:
        os.close(fd)


def registration(git, root_fd, bare, commit):
    root_info = os.fstat(root_fd)
    require(root_info.st_uid == os.geteuid(), 'root-not-owned')
    current = os.stat(git.root, follow_symlinks=False)
    require((current.st_dev, current.st_ino) == (root_info.st_dev, root_info.st_ino)
            and os.path.realpath(git.root) == git.root, 'root-identity-changed')
    require(git.text('rev-parse', '--path-format=absolute', '--git-common-dir') == bare
            and git.text('rev-parse', '--verify', 'HEAD') == commit,
            'head-or-common-mismatch')
    require(git.text('rev-parse', '--is-bare-repository') == 'false'
            and git.text('rev-parse', '--show-toplevel') == git.root,
            'linked-root-required')
    require(Git(bare, git.hooks).text('rev-parse', '--is-bare-repository') == 'true',
            'bare-repository-required')
    branch = BRANCH.fullmatch(git.text('symbolic-ref', 'HEAD'))
    require(branch is not None, 'plain-branch-required')
    admin = git.text('rev-parse', '--absolute-git-dir')
    require(os.path.dirname(admin) == os.path.join(bare, 'worktrees'),
            'linked-registration-required')
    admin_fd = canonical_directory(admin)
    try:
        require(os.fstat(admin_fd).st_uid == os.geteuid(), 'registration-not-owned')
        require(read_owned(root_fd, '.git') == os.fsencode('gitdir: ' + admin + '\n')
                and read_owned(admin_fd, 'gitdir') == os.fsencode(os.path.join(git.root, '.git') + '\n')
                and read_owned(admin_fd, 'commondir') == b'../..\n',
                'registration-backlink-mismatch')
        require(read_owned(admin_fd, 'locked').rstrip(b'\n') ==
                ('mr-pool-plain:' + branch.group(1)).encode('ascii'),
                'persistent-owned-lock-required')
    finally:
        os.close(admin_fd)
    immutable_hooks(git.hooks)
    bindings = git.read('config', '--includes', '--show-scope', '--show-origin',
                        '--path', '-z', '--get-all', 'core.hooksPath').split(b'\0')
    origin = 'file:' + git.env.get('GIT_CONFIG_GLOBAL', os.path.expanduser('~/.gitconfig'))
    require(bindings == [b'global', os.fsencode(origin), os.fsencode(git.hooks), b''],
            'managed-global-hooks-policy-required')
    for entry in git.read('config', '--null', '--list').split(b'\0'):
        key, separator, value = entry.partition(b'\n')
        key = key.lower()
        require(not (separator and key == b'core.fsmonitor' and value not in (b'', b'false')),
                'fsmonitor-program-refused')


def tree_entries(git, commit):
    process = subprocess.Popen(git.command('ls-tree', '-rz', '--full-tree', commit),
                               env=git.env, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    entries = []
    pending = b''
    try:
        while True:
            chunk = process.stdout.read(CHUNK)
            if not chunk:
                break
            pending += chunk
            while b'\0' in pending:
                record, pending = pending.split(b'\0', 1)
                header, separator, path = record.partition(b'\t')
                fields = header.split(b' ')
                require(separator and len(fields) == 3, 'invalid-tree-record')
                mode, kind, oid = fields
                require(kind == b'blob' and mode in (b'100644', b'100755', b'120000')
                        and COMMIT.fullmatch(oid.decode('ascii')) is not None,
                        'nonplain-tree-entry')
                parts = path.split(b'/')
                require(all(part and part not in (b'.', b'..') and part.lower() != b'.git'
                            for part in parts), 'unsafe-tree-path')
                entries.append((mode, oid, parts))
            require(len(pending) <= 1024 * 1024, 'tree-record-too-large')
        require(not pending and process.wait() == 0, 'tree-read-failed')
        return entries
    finally:
        process.stdout.close()
        if process.poll() is None:
            process.terminate()
        process.wait()


def parent_directory(root_fd, parts):
    directory = os.dup(root_fd)
    try:
        for part in parts:
            try:
                os.mkdir(part, 0o755, dir_fd=directory)
            except FileExistsError:
                pass
            child = os.open(part, DIRECTORY, dir_fd=directory)
            os.close(directory)
            directory = child
        return directory
    except BaseException:
        os.close(directory)
        raise


def exact_read(stream, size):
    result = stream.read(size)
    require(len(result) == size, 'truncated-blob')
    return result


def populate(git, root_fd, entries, max_bytes):
    process = subprocess.Popen(git.command('cat-file', '--batch'), env=git.env,
                               stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                               stderr=subprocess.DEVNULL)
    total = 0
    try:
        for mode, oid, parts in entries:
            process.stdin.write(oid + b'\n')
            process.stdin.flush()
            header = process.stdout.readline(256).rstrip(b'\n').split(b' ')
            require(len(header) == 3 and header[0] == oid and header[1] == b'blob'
                    and header[2].isdigit(), 'invalid-blob-header')
            size = int(header[2])
            require(size <= max_bytes - total, 'blob-byte-cap-exceeded')
            require(mode != b'120000' or 0 < size < 4096, 'invalid-symlink-size')
            directory = parent_directory(root_fd, parts[:-1])
            try:
                if mode == b'120000':
                    target = exact_read(process.stdout, size)
                    require(b'\0' not in target, 'invalid-symlink-target')
                    os.symlink(target, parts[-1], dir_fd=directory)
                else:
                    fd = os.open(parts[-1], os.O_WRONLY | os.O_CREAT | os.O_EXCL
                                 | os.O_NOFOLLOW | os.O_CLOEXEC, 0o600, dir_fd=directory)
                    with os.fdopen(fd, 'wb') as output:
                        remaining = size
                        while remaining:
                            chunk = exact_read(process.stdout, min(CHUNK, remaining))
                            output.write(chunk)
                            remaining -= len(chunk)
                        os.fchmod(output.fileno(), 0o755 if mode == b'100755' else 0o644)
                require(exact_read(process.stdout, 1) == b'\n', 'invalid-blob-terminator')
            finally:
                os.close(directory)
            total += size
        process.stdin.close()
        require(process.wait() == 0, 'blob-reader-failed')
        return dict(bytes=total, files=len(entries))
    finally:
        if not process.stdin.closed:
            process.stdin.close()
        process.stdout.close()
        if process.poll() is None:
            process.terminate()
        process.wait()


def materialize(root, bare, commit, hooks_path, max_bytes):
    require(COMMIT.fullmatch(commit) is not None and max_bytes > 0, 'invalid-arguments')
    immutable_hooks(hooks_path)
    root_fd = canonical_directory(root)
    try:
        bare_fd = canonical_directory(bare)
        os.close(bare_fd)
        git = Git(root, hooks_path)
        registration(git, root_fd, bare, commit)
        require(os.listdir(root_fd) == ['.git'], 'empty-registered-root-required')
        require(git.text('cat-file', '-t', commit) == 'commit', 'commit-required')
        entries = tree_entries(git, commit)
        result = populate(git, root_fd, entries, max_bytes)
        # Revalidate policy and persistent registration immediately before the
        # only metadata write. No checkout, filters or working-tree inspection.
        registration(git, root_fd, bare, commit)
        completed = subprocess.run(git.command('read-tree', '--reset', commit, pinned=True),
                                   env=git.env, stdout=subprocess.DEVNULL,
                                   stderr=subprocess.DEVNULL)
        require(completed.returncode == 0, 'index-population-failed')
        return result
    finally:
        os.close(root_fd)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--root', required=True)
    parser.add_argument('--bare', required=True)
    parser.add_argument('--commit', required=True)
    parser.add_argument('--hooks-path', required=True)
    parser.add_argument('--max-bytes', required=True, type=int)
    args = parser.parse_args()
    try:
        result = materialize(args.root, args.bare, args.commit, args.hooks_path, args.max_bytes)
    except (Refuse, OSError, ValueError):
        # Never disclose paths, Git stderr, object contents or caller tokens.
        print(json.dumps({'error': 'plain-materialization-refused'}), file=sys.stderr)
        return 1
    print(json.dumps(result, separators=(',', ':')))
    return 0


if __name__ == '__main__':
    sys.exit(main())
