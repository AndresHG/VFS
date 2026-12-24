"""Tests of scripts/embed_worker.py (VFS-29 D21). Run: python3 -m unittest scripts/test_embed_worker.py"""

import re
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import embed_worker  # noqa: E402


class AssetName(unittest.TestCase):
    """VFS-29 D21: the asset is named as the app asks for it (Rust's OS and ARCH names)."""

    def test_names_follow_rust(self):
        self.assertEqual(embed_worker.asset_name("Windows", "AMD64"), "vfs-embed-windows-x86_64.exe")
        self.assertEqual(embed_worker.asset_name("Darwin", "arm64"), "vfs-embed-macos-aarch64")
        self.assertEqual(embed_worker.asset_name("Linux", "x86_64"), "vfs-embed-linux-x86_64")

    def test_graphics_assets_are_told_apart(self):
        """VFS-69 R8: the graphics worker and its libraries never replace the light worker."""
        name = lambda **k: embed_worker.asset_name("Windows", "AMD64", graphics=True, **k)
        self.assertEqual(name(), "vfs-embed-graphics-windows-x86_64.exe")
        self.assertEqual(name(library="webgpu_dawn.dll"),
                         "vfs-embed-graphics-windows-x86_64-webgpu_dawn.dll")

    def test_the_app_downloads_the_published_libraries(self):
        """VFS-69 R8: a library missing on either side fails the download only after a release."""
        repo = Path(__file__).resolve().parent.parent
        rust = (repo / "crates/vfs-semantic/src/install.rs").read_text(encoding="utf-8")
        listed = re.findall(r'\("([\w.]+\.(?:dll|dylib))", [\d_]+\)', rust)
        self.assertEqual(sorted(listed), sorted(sum(embed_worker.LIBRARIES.values(), [])))


class Hello(unittest.TestCase):
    """VFS-29 R16: a worker from another version is refused before it is published."""

    def test_hello_version(self):
        self.assertTrue(embed_worker.hello_ok('{"version":"0.4.0+e1","dim":8,"background":true}', "0.4.0"))
        self.assertFalse(embed_worker.hello_ok('{"version":"0.3.9+e1","dim":8}', "0.4.0"))
        self.assertFalse(embed_worker.hello_ok("not json", "0.4.0"))


if __name__ == "__main__":
    unittest.main()
