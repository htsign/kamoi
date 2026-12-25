import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import project_version

SCRIPT = Path(__file__).with_name("project_version.py")

NO_OWN_VERSION = '[package]\nname = "sample-app"\n\n[dependencies.foo]\nversion = "0.5.0"\n'


def cargo_toml(version):
    return f'[package]\nname = "sample-app"\nrust-version = "1.85"\nversion = "{version}"\n'


class ProjectVersionTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.addCleanup(os.chdir, os.getcwd())
        os.chdir(tmp.name)
        env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
        env.update(GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")
        patcher = mock.patch.dict(os.environ, env, clear=True)
        patcher.start()
        self.addCleanup(patcher.stop)
        self.git("init", "--initial-branch=main")
        self.git("config", "user.name", "Test")
        self.git("config", "user.email", "test@example.com")

    def git(self, *args):
        subprocess.run(["git", *args], capture_output=True, check=True)

    def write(self, text):
        Path("Cargo.toml").write_text(text, encoding="utf-8", newline="\n")

    def commit(self, text):
        self.write(text)
        self.git("add", "Cargo.toml")
        self.git("commit", "--message", "Change")

    def run_script(self, *args):
        return subprocess.run([sys.executable, str(SCRIPT), *args], capture_output=True, encoding="utf-8", timeout=60)

    def assert_fails_without_a_version(self, result):
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, "")
        self.assertNotEqual(result.stderr, "")
        self.assertNotIn("Traceback", result.stderr)

    def test_prints_the_version_of_the_working_tree_or_of_the_given_revision(self):
        self.commit(cargo_toml("0.4.0"))
        self.git("branch", "old")
        self.commit(cargo_toml("0.5.0"))
        self.write(cargo_toml("0.6.0"))
        cases = [
            ("working tree", [], "0.6.0\n"),
            ("revision other than HEAD", ["old"], "0.4.0\n"),
        ]
        for name, args, expected in cases:
            with self.subTest(name):
                result = self.run_script(*args)

                self.assertEqual((result.returncode, result.stdout), (0, expected), result.stderr)

    def test_reads_the_version_when_a_comment_follows_it(self):
        self.write('[package]\nname = "sample-app"\nversion = "0.5.0"  # comment\n')

        self.assertEqual(project_version.read(), "0.5.0")

    def test_fails_when_only_a_dependency_has_a_version(self):
        self.write(NO_OWN_VERSION)

        with self.assertRaises(ValueError):
            project_version.read()
        self.assert_fails_without_a_version(self.run_script())

    def test_fails_when_cargo_toml_is_a_virtual_workspace_without_a_package_section(self):
        self.write('[workspace]\nmembers = ["app"]\n')

        with self.assertRaises(ValueError):
            project_version.read()
        self.assert_fails_without_a_version(self.run_script())

    def test_fails_when_there_is_no_cargo_toml(self):
        self.assert_fails_without_a_version(self.run_script())

    def test_fails_when_the_revision_does_not_exist(self):
        self.commit(cargo_toml("0.5.0"))

        self.assert_fails_without_a_version(self.run_script("no-such-ref"))

    def test_replace_changes_only_the_own_version(self):
        cases = [
            (
                "other versions in and below the package section",
                '[package]\nname = "sample-app"\nrust-version = "0.5.0"\nversion = "{}"\n'
                '\n[package.metadata.tool]\nversion = "0.5.0"\n\n[dependencies]\nfoo = {{ version = "0.5.0" }}\n',
            ),
            ("comment after the version", '[package]\nname = "sample-app"\nversion = "{}"  # comment\n'),
        ]
        for name, template in cases:
            with self.subTest(name):
                result = project_version.replace("Cargo.toml", template.format("0.5.0"), "0.5.1")

                self.assertEqual(result, template.format("0.5.1"))

    def test_replace_raises_value_error_when_the_own_version_is_missing(self):
        self.commit(cargo_toml("0.5.0"))
        cases = [
            ("Cargo.toml", NO_OWN_VERSION),
            ("Cargo.lock", 'version = 4\n\n[[package]]\nname = "foo"\nversion = "0.5.0"\n'),
        ]
        for path, text in cases:
            with self.subTest(path=path):
                with self.assertRaises(ValueError):
                    project_version.replace(path, text, "0.5.1")


if __name__ == "__main__":
    unittest.main()
