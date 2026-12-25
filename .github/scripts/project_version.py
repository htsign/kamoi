"""Where this project keeps its version: Cargo.toml and Cargo.lock.

Usage: python3 project_version.py [REV]
Prints the version in the working tree, or at the git revision REV. Run at the repository root.
The workflows and backport_merge.py use only FILES, read, name and replace, so another language needs only another version of this file.
"""
import re
import subprocess
import sys
from pathlib import Path

FILES = ("Cargo.toml", "Cargo.lock")
PACKAGE = re.compile(r"^\[package\]\n(.*?)(?=^\[|\Z)", re.MULTILINE | re.DOTALL)


def git_show(rev, path):
    return subprocess.run(["git", "show", f"{rev}:{path}"], capture_output=True, encoding="utf-8", check=True).stdout


def package_field(toml, field):
    section = PACKAGE.search(toml)
    m = section and re.compile(rf'^{field} = "([^"]*)"[ \t]*(?:#.*)?$', re.MULTILINE).search(toml, section.start(1), section.end(1))
    if not m:
        raise ValueError(f'Cargo.toml has no {field} = "..." in [package]')
    return m


def manifest_field(field, rev):
    toml = Path("Cargo.toml").read_text(encoding="utf-8") if rev is None else git_show(rev, "Cargo.toml")
    return package_field(toml, field).group(1)


def read(rev=None):
    return manifest_field("version", rev)


def name(rev):
    """Return the package name at the git revision rev."""
    return manifest_field("name", rev)


def replace(path, text, version):
    """Return text, the contents of path (one of FILES), with this project's version set to version."""
    if path == "Cargo.toml":
        m = package_field(text, "version")
    else:
        package = name("HEAD")
        m = re.search(rf'^name = "{re.escape(package)}"\nversion = "([^"]*)"$', text, re.MULTILINE)
        if not m:
            raise ValueError(f"Cargo.lock has no package {package}")
    return text[: m.start(1)] + version + text[m.end(1) :]


if __name__ == "__main__":
    try:
        print(read(*sys.argv[1:2]))
    except (ValueError, OSError) as e:
        sys.exit(str(e))
    except subprocess.CalledProcessError as e:
        sys.exit(e.stderr.strip())
