#!/usr/bin/python3
"""Verify the explicit setup entry point without touching the user's shell."""

import importlib.machinery
import importlib.util
import os
from pathlib import Path
import tempfile
import unittest
from unittest import mock


ROOT = Path(__file__).resolve().parents[3]
loader = importlib.machinery.SourceFileLoader("hyprcorrect_setup", str(ROOT / "setup"))
spec = importlib.util.spec_from_loader(loader.name, loader)
setup = importlib.util.module_from_spec(spec)
loader.exec_module(setup)


class SetupTests(unittest.TestCase):
    def test_fixed_locations_and_no_path_lookup(self):
        base = Path("/example")
        self.assertEqual(setup.candidates(base), [base / ".local/bin/hyprcorrect", base / ".cargo/bin/hyprcorrect", Path("/usr/bin/hyprcorrect")])

    def test_alias_is_pinned_even_if_the_path_is_replaced(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            binary = root / "binary"
            binary.write_bytes(b"original")
            binary.chmod(0o700)
            alias = root / "hyprcorrect"
            alias.symlink_to(binary)
            fd = setup.open_binary(alias)
            try:
                alias.unlink()
                alias.write_bytes(b"replacement")
                self.assertEqual(os.read(fd, 32), b"original")
            finally:
                os.close(fd)

    def test_fifo_directory_nonexecutable_and_writable_binary_are_refused(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            binary = root / "binary"
            binary.write_bytes(b"no")
            fifo = root / "fifo"
            os.mkfifo(fifo, 0o700)
            for path in (root, binary, fifo, Path("relative")):
                with self.assertRaises(ValueError):
                    setup.open_binary(path)
            binary.chmod(0o777)
            with self.assertRaises(ValueError):
                setup.open_binary(binary)

    def test_setup_executes_only_native_bash_install_with_a_pinned_descriptor(self):
        with tempfile.TemporaryDirectory() as directory:
            binary = Path(directory) / "hyprcorrect"
            binary.write_bytes(b"fixture")
            binary.chmod(0o700)
            def execute(path, args):
                self.assertTrue(path.startswith("/proc/self/fd/"))
                self.assertEqual(args, [str(binary), "input", "install", "bash"])
                self.assertTrue(os.get_inheritable(int(path.rsplit("/", 1)[1])))
                raise SystemExit(0)
            with mock.patch.object(os, "execv", execute), self.assertRaises(SystemExit) as result:
                setup.main(["--binary", str(binary)])
            self.assertEqual(result.exception.code, 0)


if __name__ == "__main__":
    unittest.main()
