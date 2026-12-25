"""Exercise the distribution checks without building native extensions."""

import tempfile
import unittest
from pathlib import Path

from check_wheels import check


class WheelChecks(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.dist = Path(temp.name)
        for minor in range(11, 16):
            for platform in (
                "manylinux_2_28_x86_64",
                "manylinux_2_28_aarch64",
                "musllinux_1_2_x86_64",
                "musllinux_1_2_aarch64",
                "macosx_11_0_arm64",
                "win_amd64",
                "win_arm64",
            ):
                (
                    self.dist / f"recurs-1.2.3-cp3{minor}-cp3{minor}-{platform}.whl"
                ).touch()

    def test_release_requires_exact_source(self):
        check(self.dist, "1.2.3")
        with self.assertRaises(ValueError):
            check(self.dist, "1.2.3", sdist=True)
        (self.dist / "recurs-1.2.3.tar.gz").touch()
        check(self.dist, "1.2.3", sdist=True)

    def test_missing_windows_arm(self):
        (self.dist / "recurs-1.2.3-cp311-cp311-win_arm64.whl").unlink()
        with self.assertRaisesRegex(ValueError, "win_arm64"):
            check(self.dist, "1.2.3")

    def test_commit_matrix_only_omits_macos(self):
        for wheel in self.dist.glob("*-macosx_*.whl"):
            wheel.unlink()
        check(self.dist, "1.2.3", without_macos=True)
        with self.assertRaisesRegex(ValueError, "macosx"):
            check(self.dist, "1.2.3")
        with self.assertRaisesRegex(ValueError, "require macOS"):
            check(self.dist, "1.2.3", sdist=True, without_macos=True)
        (self.dist / "recurs-1.2.3-cp311-cp311-win_arm64.whl").unlink()
        with self.assertRaisesRegex(ValueError, "win_arm64"):
            check(self.dist, "1.2.3", without_macos=True)

    def test_reject_intel_mac(self):
        (self.dist / "recurs-1.2.3-cp311-cp311-macosx_10_12_x86_64.whl").touch()
        with self.assertRaisesRegex(ValueError, "x86_64"):
            check(self.dist, "1.2.3")

    def test_duplicate_mac_target(self):
        (self.dist / "recurs-1.2.3-cp311-cp311-macosx_12_0_arm64.whl").touch()
        with self.assertRaisesRegex(ValueError, "macosx_12_0"):
            check(self.dist, "1.2.3")

    def test_wrong_macos_baseline(self):
        wheel = self.dist / "recurs-1.2.3-cp314-cp314-macosx_11_0_arm64.whl"
        wheel.rename(wheel.with_name(wheel.name.replace("11_0", "15_0")))
        with self.assertRaisesRegex(ValueError, "15_0"):
            check(self.dist, "1.2.3")

    def test_wrong_glibc_baseline(self):
        wheel = self.dist / "recurs-1.2.3-cp314-cp314-manylinux_2_28_x86_64.whl"
        wheel.rename(wheel.with_name(wheel.name.replace("2_28", "2_34")))
        with self.assertRaisesRegex(ValueError, "2_34"):
            check(self.dist, "1.2.3")


if __name__ == "__main__":
    unittest.main()
