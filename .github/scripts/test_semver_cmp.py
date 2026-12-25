import subprocess
import sys
import unittest
from pathlib import Path

from semver_cmp import compare

SCRIPT = Path(__file__).with_name("semver_cmp.py")


def run_cli(*args):
    return subprocess.run([sys.executable, str(SCRIPT), *args], capture_output=True, encoding="utf-8", timeout=60)


class CompareTest(unittest.TestCase):
    def test_orders_versions_by_semver_precedence(self):
        cases = [
            ("1.9.0", "1.10.0", "up"),
            ("1.0.0", "0.9.9", "down"),
            ("1.0.0-rc.1", "1.0.0", "up"),
            ("1.0.0-rc.2", "1.0.0-rc.10", "up"),
            ("1.0.0-1", "1.0.0-alpha", "up"),
            ("1.0.0-alpha", "1.0.0-alpha.1", "up"),
            ("1.0.0+a", "1.0.0+b", "eq"),
        ]
        for base, head, expected in cases:
            with self.subTest(base=base, head=head):
                self.assertEqual(compare(base, head), expected)


class CliTest(unittest.TestCase):
    def test_prints_the_result_and_exits_with_zero(self):
        result = run_cli("0.5.0", "0.5.1")

        self.assertEqual((result.returncode, result.stdout), (0, "up\n"), result.stderr)

    def test_exits_with_non_zero_and_a_message_on_stderr_for_an_invalid_version(self):
        result = run_cli("0.5.0", "0.5")

        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, "")
        self.assertNotEqual(result.stderr, "")
        self.assertNotIn("Traceback", result.stderr)


if __name__ == "__main__":
    unittest.main()
