"""Merge main into a backport branch cut from develop, resolving the version conflict in the files of project_version.

Usage: python3 backport_merge.py MAIN_REF
Run at the repository root, on the backport branch. Merges MAIN_REF with --no-ff, sets the version in those
files to the one from backport_version.next_version, and prints it.
Exit status:
  0  merged; the new version is printed
  1  other error (wrong arguments, versions that break the hotfix rules, more than one merge base, a failing git
     command or file operation, a merge already in progress, uncommitted changes in the index or in tracked files);
     the message is printed to stderr. A merge this script has started is aborted; a merge that was already in
     progress is left untouched
  2  conflicts outside the version lines, or in the files of project_version when the package name differs between the
     merge-base, HEAD and MAIN_REF; the merge is aborted and the conflicted files are printed to stderr
  3  nothing to backport (no difference from the merge-base to MAIN_REF)
"""
import subprocess
import sys
import tempfile
from pathlib import Path

import project_version
from backport_version import next_version


def git(*args, check=True):
    return subprocess.run(["git", *args], capture_output=True, encoding="utf-8", check=check)


def resolve_by_version(path, version):
    with tempfile.TemporaryDirectory() as tmp:
        files = []
        for stage in (2, 1, 3):
            shown = git("show", f":{stage}:{path}", check=False)
            if shown.returncode != 0:
                return False
            text = project_version.replace(path, shown.stdout, version)
            file = Path(tmp) / str(stage)
            file.write_text(text, encoding="utf-8", newline="\n")
            files.append(str(file))
        merged = git("merge-file", "--stdout", *files, check=False)
    if merged.returncode != 0:
        return False
    Path(path).write_text(merged.stdout, encoding="utf-8", newline="\n")
    git("add", path)
    return True


def set_version(path, version):
    file = Path(path)
    text = project_version.replace(path, file.read_text(encoding="utf-8"), version)
    file.write_text(text, encoding="utf-8", newline="\n")
    git("add", path)


def merge_in_progress():
    return git("rev-parse", "--quiet", "--verify", "MERGE_HEAD", check=False).returncode == 0


def backport(main_ref):
    if merge_in_progress():
        sys.exit("a merge is already in progress; conclude or abort it first")
    status = git("status", "--porcelain", "--untracked-files=no").stdout
    if status:
        sys.exit(f"uncommitted changes in the index or in tracked files; commit or stash them first:\n{status.rstrip()}")
    merge_bases = git("merge-base", "--all", "HEAD", main_ref).stdout.split()
    if len(merge_bases) != 1:
        sys.exit(f"HEAD and {main_ref} have {len(merge_bases)} merge bases; merge {main_ref} into develop by hand")
    merge_base = merge_bases[0]
    if git("diff", "--quiet", merge_base, main_ref, check=False).returncode == 0:
        sys.exit(3)
    try:
        version = next_version(project_version.read(merge_base), project_version.read("HEAD"), project_version.read(main_ref))
    except ValueError as e:
        sys.exit(str(e))
    merge = git("merge", "--no-ff", "--no-commit", main_ref, check=False)
    if not merge_in_progress():
        sys.exit((merge.stderr or merge.stdout).strip() or f"git merge {main_ref} did not start a merge")
    conflicted = [path for path in git("diff", "-z", "--name-only", "--diff-filter=U").stdout.split("\0") if path]
    renamed = len({project_version.name(rev) for rev in (merge_base, "HEAD", main_ref)}) > 1
    unresolved = []
    for path in conflicted:
        if path not in project_version.FILES or renamed or not resolve_by_version(path, version):
            unresolved.append(path)
    if unresolved:
        git("merge", "--abort")
        print(f"Conflicts that need to be resolved by hand: {' '.join(unresolved)}", file=sys.stderr)
        sys.exit(2)
    for path in project_version.FILES:
        set_version(path, version)
    git("commit", "--message", f"Backport {main_ref} into develop as v{version}")
    print(version)


def main():
    if len(sys.argv) != 2:
        sys.exit("Usage: python3 backport_merge.py MAIN_REF")
    try:
        backport(sys.argv[1])
    except (subprocess.CalledProcessError, OSError, ValueError) as e:
        if merge_in_progress():
            git("merge", "--abort", check=False)
        stderr = e.stderr.strip() if isinstance(e, subprocess.CalledProcessError) else ""
        sys.exit(stderr or str(e))


if __name__ == "__main__":
    main()
