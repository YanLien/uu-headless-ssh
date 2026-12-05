"""Run the installed exec entry without a PTY against a local TERM substitute.

Real subprocesses execute POSIX code and receive signals. UU ownership and its
Close acknowledgement are replaced; no remote device or login is accessed.
"""
import hashlib
import json
import os
from pathlib import Path
import select
import signal
import socket
import struct
import subprocess
import threading
import time
import unittest
import uuid

from test_native_terminal import LOCAL_TMP, read_frame, write_frame

ROOT = Path(__file__).resolve().parent.parent
FRONTEND = ROOT / "bin/uu"


class Remote:
    """A private IPC endpoint executes only this test's sh process group."""

    def __init__(self, fragment=False, reject_open=False):
        self.device = uuid.uuid4().hex[:16]
        directory = Path(LOCAL_TMP) / f"uu-headless-{os.geteuid()}"
        directory.mkdir(mode=0o700, exist_ok=True)
        self.path = directory / (hashlib.sha256(self.device.encode()).hexdigest()[:20] + ".sock")
        self.listener = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.listener.bind(str(self.path))
        self.listener.listen(4)
        self.listener.settimeout(0.1)
        self.stop = threading.Event()
        self.executing = threading.Event()
        self.closed = threading.Event()
        self.fragmented = threading.Event()
        self.reject_open = reject_open
        self.fragment = fragment
        self.operations = []
        self.child = None
        self.error = None
        self.thread = threading.Thread(target=self.serve, daemon=True)

    def kill_child(self):
        if self.child is not None:
            if self.child.poll() is None:
                os.killpg(self.child.pid, signal.SIGKILL)
            self.child.wait(timeout=3)

    def serve(self):
        try:
            while not self.stop.is_set():
                try:
                    connection, _ = self.listener.accept()
                except socket.timeout:
                    continue
                with connection:
                    connection.settimeout(5)
                    first = read_frame(connection)
                    self.operations.append(first if isinstance(first, str) else "request")
                    if first == 'Features':
                        write_frame(connection, {'Capabilities': {'protocol_version': 1, 'exec': True, 'files': True, 'remove_file': True}})
                        continue
                    if first == "Ping":
                        write_frame(connection, {"Pong": 1})
                        continue
                    assert first == "OpenExec"
                    if self.reject_open:
                        write_frame(connection, {"OpenExecFailed": {"cleanup_confirmed": True, "owned": None}})
                        continue
                    write_frame(connection, {"ReadyExec": {"session": 9, "owned": 9, "shell": "sh"}})
                    bootstrap = read_frame(connection)
                    assert "Input" in bootstrap
                    command = bytes(bootstrap["Input"]).decode().rstrip("\r")
                    self.child = subprocess.Popen(["sh", "-c", "exec 2>&1; " + command],
                                                  stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                                  start_new_session=True)
                    output_open = True
                    while not self.stop.is_set():
                        watched = [connection] + ([self.child.stdout] if output_open else [])
                        readable, _, _ = select.select(watched, [], [], 0.1)
                        if connection in readable:
                            message = read_frame(connection)
                            if message == "Close":
                                self.operations.append("Close")
                                self.kill_child()
                                write_frame(connection, "Closed")
                                self.closed.set()
                                break
                            assert "Input" in message
                            self.child.stdin.write(bytes(message["Input"]))
                            self.child.stdin.flush()
                        if output_open and self.child.stdout in readable:
                            block = os.read(self.child.stdout.fileno(), 8192)
                            if not block:
                                output_open = False
                            else:
                                if b"__UU_EXEC_BEGIN_" in block:
                                    self.executing.set()
                                message = {"Output": list(block)}
                                if self.fragment and b"__UU_EXEC_BEGIN_" in block:
                                    payload = json.dumps(message).encode()
                                    connection.sendall(struct.pack("!I", len(payload)) + payload[:5])
                                    self.fragmented.set()
                                    time.sleep(0.15)
                                    connection.sendall(payload[5:])
                                else:
                                    write_frame(connection, message)
        except Exception as error:
            if not self.stop.is_set():
                self.error = type(error).__name__
        finally:
            self.kill_child()

    def __enter__(self):
        self.thread.start()
        return self

    def __exit__(self, *_error):
        self.stop.set()
        self.listener.close()
        self.thread.join(timeout=5)
        self.kill_child()
        if self.child:
            self.child.stdin.close()
            self.child.stdout.close()
        self.path.unlink()


class ExecCliTests(unittest.TestCase):
    def invoke(self, remote, *arguments, input=None):
        result = subprocess.run([str(FRONTEND), "exec", remote.device, "--json", *arguments],
                                input=input, capture_output=True, text=True, timeout=10)
        return result, json.loads(result.stdout)

    def test_rejected_open_does_not_claim_a_cleanup_failure_or_send_script(self):
        """A busy broker can reject before creation and explicitly confirm cleanup."""
        with Remote(reject_open=True) as remote:
            result, report = self.invoke(remote, "--command", "echo must_not_run")
            self.assertEqual(result.returncode, 1)
            self.assertEqual(report['error'], 'execution_open_rejected')
            self.assertTrue(report['cleanup_confirmed'])
            self.assertIsNone(report['session_id'])
            self.assertNotIn('Close', remote.operations)
            self.assertIsNone(remote.child)

    def test_piped_unicode_script_preserves_output_and_nonzero_status(self):
        """No local TTY is allocated; source travels through stdin and code 37 survives."""
        with Remote() as remote:
            result, report = self.invoke(remote, input="printf '你好'; exit 37")
            self.assertEqual(result.returncode, 37, result.stderr)
            self.assertEqual(report["output"], "你好")
            self.assertEqual(report["exit_code"], 37)
            self.assertTrue(report["cleanup_confirmed"])
            self.assertTrue(remote.closed.is_set())
            self.assertIsNone(remote.error)

    def test_argv_flags_are_literal_and_success_waits_for_cleanup(self):
        """An executable's --help/--config arguments are never launcher options."""
        with Remote() as remote:
            result, report = self.invoke(remote, "--", "printf", "%s|%s", "--help", "--config")
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(report["output"], "--help|--config")
            self.assertTrue(report["ok"])
            self.assertTrue(remote.closed.is_set())

    def test_timeout_returns_124_after_owned_cleanup(self):
        """Timeout ends this test's process group and confirms Close before returning."""
        with Remote() as remote:
            result, report = self.invoke(remote, "--command", "sleep 30", "--timeout", "1")
            self.assertEqual(result.returncode, 124, result.stderr)
            self.assertTrue(report["timed_out"])
            self.assertTrue(report["cleanup_confirmed"])
            self.assertIsNotNone(remote.child.poll())

    def test_sigterm_cancels_execution_without_leaving_its_process(self):
        """A task runner terminating the foreground process still receives cleanup JSON."""
        with Remote() as remote:
            child = subprocess.Popen([str(FRONTEND), "exec", remote.device, "--json", "--command", "sleep 30"],
                                     stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
            try:
                self.assertTrue(remote.executing.wait(5))
                child.send_signal(signal.SIGTERM)
                output, error = child.communicate(timeout=10)
            finally:
                if child.poll() is None:
                    child.kill()
                    child.wait()
            report = json.loads(output)
            self.assertEqual(child.returncode, 130, error)
            self.assertTrue(report["cancelled"])
            self.assertTrue(report["cleanup_confirmed"])
            self.assertIsNotNone(remote.child.poll())

    def test_invalid_stdin_fails_before_remote_open(self):
        """Malformed script data cannot allocate an owned remote session."""
        with Remote() as remote:
            result, report = self.invoke(remote, input="bad\x00script")
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(report["error"], "script_stdin_contains_nul")
            self.assertNotIn("OpenExec", remote.operations)

    def test_cancel_during_a_partial_frame_preserves_cleanup_ack(self):
        """Cancel between header and payload; cleanup must resume the same reader."""
        with Remote(fragment=True) as remote:
            child = subprocess.Popen([str(FRONTEND), "exec", remote.device, "--json", "--command", "sleep 30"],
                                     stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
            try:
                self.assertTrue(remote.fragmented.wait(5))
                child.send_signal(signal.SIGTERM)
                output, error = child.communicate(timeout=10)
            finally:
                if child.poll() is None:
                    child.kill()
                    child.wait()
            report = json.loads(output)
            self.assertEqual(child.returncode, 130, error)
            self.assertTrue(report["cancelled"])
            self.assertTrue(report["cleanup_confirmed"])
            self.assertTrue(remote.closed.is_set())


if __name__ == "__main__":
    unittest.main()
