import hashlib
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).with_name("homebrew_formula.py")
ARCHIVES = [
    "morsekit_Darwin_arm64.tar.gz",
    "morsekit_Darwin_x86_64.tar.gz",
    "morsekit_Linux_arm64.tar.gz",
    "morsekit_Linux_x86_64.tar.gz",
]


class FormulaTest(unittest.TestCase):
    def test_formula_contains_archives_and_hashes(self):
        with tempfile.TemporaryDirectory() as directory:
            for name in ARCHIVES:
                (Path(directory) / name).write_text(name)
            result = subprocess.run(
                [sys.executable, SCRIPT, "v0.1.0", directory],
                check=True,
                text=True,
                capture_output=True,
            ).stdout
            for name in ARCHIVES:
                self.assertIn(f"/v0.1.0/{name}", result)
                self.assertIn(hashlib.sha256(name.encode()).hexdigest(), result)
            self.assertIn('version "0.1.0"', result)

    def test_rejects_invalid_tag(self):
        result = subprocess.run(
            [sys.executable, SCRIPT, "invalid", "."],
            text=True,
            capture_output=True,
        )
        self.assertNotEqual(result.returncode, 0)


if __name__ == "__main__":
    unittest.main()
