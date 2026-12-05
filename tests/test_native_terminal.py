"""Exercise the installed Rust client with local PTYs and a fake IPC broker.

The socket and TTY behavior is real. UU, Windows, SSH and remote session deletion
are replaced by a scoped-handshake fixture that acknowledges Close explicitly.
"""
import fcntl
import json
import os
from pathlib import Path
import pty
import select
import shutil
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import termios
import threading
import time
import unittest

BACKEND = Path(__file__).resolve().parent.parent / "bin/uuremote-viewer"
FRONTEND = BACKEND.with_name("uu-headless")
LOCAL_TMP = "/private/tmp" if sys.platform == "darwin" else "/tmp"
READY = b"__LOCAL_TEST_READY__"


def read_frame(connection):
    def exact(length):
        result = bytearray()
        while len(result) < length:
            block = connection.recv(length - len(result))
            if not block:
                raise EOFError("local fixture connection closed")
            result.extend(block)
        return bytes(result)

    size = struct.unpack("!I", exact(4))[0]
    if size > 65536:
        raise ValueError("local fixture frame limit")
    return json.loads(exact(size))


def write_frame(connection, message):
    payload = json.dumps(message).encode()
    connection.sendall(struct.pack("!I", len(payload)) + payload)


class Broker:
    """One synthetic owned session; only local protocol operations are recorded."""

    def __init__(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="uu-native-pty-", dir=LOCAL_TMP)
        self.path = str(Path(self.temporary.name) / "s")
        self.listener = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.listener.bind(self.path)
        self.listener.listen(1)
        self.listener.settimeout(5)
        self.messages = []
        self.error = None
        self.closed = threading.Event()
        self.resized = threading.Event()
        self.thread = threading.Thread(target=self.serve, daemon=True)
        self.thread.start()

    def serve(self):
        try:
            connection, _ = self.listener.accept()
            with connection:
                connection.settimeout(5)
                self.messages.append(read_frame(connection))
                write_frame(connection, {"ReadyScoped": {"session": 9, "owned": 9}})
                write_frame(connection, {"Output": list(READY)})
                while True:
                    message = read_frame(connection)
                    self.messages.append(message)
                    if isinstance(message, dict) and "Resize" in message:
                        self.resized.set()
                    if message == "Close":
                        write_frame(connection, "Closed")
                        self.closed.set()
                        return
        except Exception as error:
            self.error = error

    def __enter__(self):
        return self

    def __exit__(self, *_error):
        self.listener.close()
        self.thread.join(timeout=6)
        self.temporary.cleanup()


class PtyClient:
    """Keep the real PTY alive until this test's child confirms cleanup and exits."""

    def __init__(self, path):
        self.pid, self.master = pty.fork()
        if self.pid == 0:
            os.execv(str(BACKEND), [str(BACKEND), "terminal-local", path])
            os._exit(127)
        self.status = None

    def ready(self):
        deadline = time.monotonic() + 5
        retained = b""
        while time.monotonic() < deadline:
            readable, _, _ = select.select([self.master], [], [], 0.1)
            if readable:
                retained = (retained + os.read(self.master, 4096))[-8192:]
                if READY in retained:
                    return
        raise TimeoutError("Rust terminal did not become ready")

    def wait(self):
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            pid, status = os.waitpid(self.pid, os.WNOHANG)
            if pid:
                self.status = os.waitstatus_to_exitcode(status)
                return self.status
            time.sleep(0.02)
        raise TimeoutError("Rust terminal did not finish cleanup")

    def __enter__(self):
        return self

    def __exit__(self, *_error):
        try:
            if self.status is None:
                pid, _status = os.waitpid(self.pid, os.WNOHANG)
                if not pid:
                    os.kill(self.pid, signal.SIGKILL)
                    os.waitpid(self.pid, 0)
        finally:
            os.close(self.master)


@unittest.skipUnless(BACKEND.is_file(), "Build the Rust backend first")
class NativeTerminalTests(unittest.TestCase):
    def assert_closed(self, broker):
        self.assertIsNone(broker.error)
        self.assertTrue(broker.closed.is_set(), "local exit must wait for the cleanup ack")
        self.assertEqual(broker.messages[-1], "Close")

    def test_resize_and_detach_reach_the_same_native_client(self):
        """Ghostty geometry reaches IPC; the detach key never becomes shell input."""
        with Broker() as broker, PtyClient(broker.path) as client:
            client.ready()
            fcntl.ioctl(client.master, termios.TIOCSWINSZ, struct.pack("HHHH", 53, 161, 0, 0))
            os.kill(client.pid, signal.SIGWINCH)
            self.assertTrue(broker.resized.wait(2))
            os.write(client.master, b"\x1d")
            self.assertEqual(client.wait(), 0)
            self.assert_closed(broker)
            self.assertIn({"Resize": [161, 53]}, broker.messages)
            self.assertFalse(any(isinstance(message, dict) and "Input" in message for message in broker.messages))

    def test_sigterm_waits_for_cleanup_with_the_pty_still_open(self):
        """Ending a local task runs the Close/Closed exchange before exiting."""
        with Broker() as broker, PtyClient(broker.path) as client:
            client.ready()
            os.kill(client.pid, signal.SIGTERM)
            self.assertEqual(client.wait(), 0)
            self.assert_closed(broker)

    def test_tty_setup_failure_still_closes_the_owned_session(self):
        """Failure after Open must not abandon cleanup because raw mode failed."""
        with Broker() as broker:
            result = subprocess.run([str(BACKEND), "terminal-local", broker.path],
                                    stdin=subprocess.DEVNULL, capture_output=True, timeout=5)
            self.assertEqual(result.returncode, 2)
            self.assertIn(b"requires a local TTY", result.stderr)
            self.assert_closed(broker)

    def test_check_startup_failure_still_returns_json(self):
        """A local setup error stays machine-readable before any broker starts."""
        with tempfile.TemporaryDirectory(prefix="uu-native-check-", dir=LOCAL_TMP) as temporary:
            root = Path(temporary)
            (root / "bin").mkdir()
            executable = root / "bin/uu-headless"
            shutil.copy2(FRONTEND, executable)
            (root / "config.json").write_text(json.dumps({"uu_device_id": "a" * 16}))
            result = subprocess.run([str(executable), "ssh", "--check"],
                                    capture_output=True, timeout=5)
            self.assertNotEqual(result.returncode, 0)
            self.assertIs(json.loads(result.stdout)["ok"], False)

    def test_invalid_ssh_configuration_returns_json_before_open(self):
        """Reject shell syntax in the destination without touching any socket."""
        with tempfile.TemporaryDirectory(prefix="uu-native-check-", dir=LOCAL_TMP) as temporary:
            config = Path(temporary) / "config.json"
            config.write_text(json.dumps({"uu_device_id": "a" * 16, "ssh_host": "host;exit",
                                          "ssh_user": "test", "ssh_port": 22}))
            result = subprocess.run([str(BACKEND), "terminal-ssh-local", str(Path(LOCAL_TMP) / "nonexistent-uu-fixture"),
                                     str(config), "a" * 16, "--check"], capture_output=True, timeout=5)
            self.assertNotEqual(result.returncode, 0)
            self.assertIs(json.loads(result.stdout)["ok"], False)


if __name__ == "__main__":
    unittest.main()
