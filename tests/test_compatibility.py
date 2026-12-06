"""Legacy Python entry points delegate once, without PTYs, sockets, or login IO."""
import unittest
from unittest.mock import patch

import connect
from scripts import terminal


class CompatibilityTests(unittest.TestCase):
    def test_old_entry_points_preserve_arguments_and_replace_the_process(self):
        for module, mode, arguments, forwarded_arguments in [
            (connect, "check", ["--check"], []),
            (connect, "connect", ["office"], ["office"]),
            (terminal, "terminal", ["--device", "synthetic", "--session", "7"], ["--device", "synthetic", "--session", "7"]),
        ]:
            with self.subTest(mode=mode), patch.object(module.sys, "argv", ["legacy", *arguments]), \
                    patch.object(module.os, "execv") as execute:
                module.main()
                executable, forwarded = execute.call_args.args
                self.assertTrue(executable.endswith("/bin/uu-headless"))
                self.assertEqual(forwarded, [executable, mode, *forwarded_arguments])


if __name__ == "__main__":
    unittest.main()
