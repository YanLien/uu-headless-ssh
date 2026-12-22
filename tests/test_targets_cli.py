"""Run named-target commands against fake IPC and device-list processes.

The installed Rust executables and Unix sockets are real; device discovery and
the UU terminal service are replaced. No remote session or SSH process opens.
"""
import hashlib
import fcntl
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import unittest
import uuid

from test_native_terminal import LOCAL_TMP, read_frame, write_frame

ROOT = Path(__file__).resolve().parent.parent
FRONTEND = ROOT / "bin/uu-headless"


class Endpoint:
    """A synthetic direct UU device; an unexpected Open is a test failure."""

    def __init__(self):
        self.device = uuid.uuid4().hex[:16]
        directory = Path(LOCAL_TMP) / f"uu-headless-{os.geteuid()}"
        directory.mkdir(mode=0o700, exist_ok=True)
        self.path = directory / (hashlib.sha256(self.device.encode()).hexdigest()[:20] + ".sock")
        self.lock_path = self.path.with_suffix(".lock")
        self.lock_preexisted = self.lock_path.exists()
        self.listener = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.listener.bind(str(self.path))  # Exclusive bind; never unlink an existing path.
        self.listener.listen(4)
        self.listener.settimeout(0.1)
        self.stop = threading.Event()
        self.messages = []
        self.error = None
        self.thread = threading.Thread(target=self.serve, daemon=True)

    def serve(self):
        try:
            while not self.stop.is_set():
                try:
                    connection, _ = self.listener.accept()
                except socket.timeout:
                    continue
                with connection:
                    connection.settimeout(4)
                    message = read_frame(connection)
                    self.messages.append(message)
                    if message == "Ping":
                        write_frame(connection, {"Pong": 1})
                    elif message == "List":
                        write_frame(connection, {"Sessions": []})
                    elif message == "Disconnect":
                        write_frame(connection, {"Disconnected": {"cleanup_confirmed": True,
                                                                  "pending_sessions": [], "ownership_unconfirmed": False}})
                    elif message == "Recover":
                        write_frame(connection, {"Recovery": {"cleanup_confirmed": True,
                                                               "removed": [], "resolved": [], "pending": []}})
                    else:
                        raise AssertionError("unexpected operation on direct endpoint")

        except Exception as error:
            if not self.stop.is_set():
                self.error = error

    def __enter__(self):
        self.thread.start()
        return self

    def __exit__(self, *_error):
        self.stop.set()
        self.thread.join(timeout=5)
        self.listener.close()
        self.path.unlink()
        if not self.lock_preexisted:
            self.lock_path.unlink(missing_ok=True)


@unittest.skipUnless(FRONTEND.is_file(), "Build the native client first")
class TargetCliTests(unittest.TestCase):
    def test_english_help_and_diagnostics_under_chinese_locale(self):
        """Application messages stay in English even when the host requests Chinese."""
        env = dict(os.environ, UU_LANG="zh", LANG="zh_CN.UTF-8", LC_ALL="zh_CN.UTF-8")
        for command, expected in [
            ([FRONTEND, "--help"], "Remote terminals over UU"),
            ([FRONTEND, "exec", "--shell", "invalid"], "Invalid execution shell"),
            ([FRONTEND, "check", "missing", "--config", "/dev/null"], "Invalid connection configuration"),
            ([FRONTEND.with_name("uuremote-viewer"), "terminal-exec-local", "unused"],
             "Execution request is missing"),
        ]:
            env.pop("UU_EXEC_REQUEST", None)
            with self.subTest(command=command):
                result = subprocess.run(command, env=env, capture_output=True, timeout=5)
                text = (result.stdout + result.stderr).decode()
                self.assertIn(expected, text)
                self.assertNotRegex(text, r"[\u3400-\u9fff]")

    def run_cli(self, *arguments):
        return subprocess.run([str(FRONTEND), *arguments], capture_output=True, text=True, timeout=8)

    def test_cleanup_reuses_connection_without_opening_a_terminal(self):
        """Recovery uses the existing broker and its management RPC, never Open."""
        with Endpoint() as endpoint:
            result = self.run_cli("cleanup", endpoint.device, "--json")
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIs(json.loads(result.stdout)["cleanup_confirmed"], True)
            self.assertEqual(endpoint.messages, ["Ping", "Recover"])

    def test_offline_cleanup_inspection_needs_no_login_and_creates_no_state(self):
        """A new installation can inspect missing recovery state entirely offline."""
        with tempfile.TemporaryDirectory(prefix="uu-recovery-", dir=LOCAL_TMP) as temporary:
            state = Path(temporary) / "absent"
            environment = dict(os.environ, UU_HEADLESS_STATE_DIR=str(state),
                               UU_HEADLESS_AUTH_CONFIG=str(Path(temporary) / "no-login"))
            result = subprocess.run([str(FRONTEND), "cleanup", "a" * 16, "--list", "--json"],
                                    env=environment, capture_output=True, text=True, timeout=8)
            self.assertEqual(result.returncode, 0, result.stderr)
            report = json.loads(result.stdout)
            self.assertIs(report["remote_checked"], False)
            self.assertEqual(report["records"], [])
            self.assertFalse(state.exists())

    def test_forgetting_a_record_requires_the_connection_to_be_stopped(self):
        """The device startup flock prevents deleting ownership under a live broker."""
        with tempfile.TemporaryDirectory(prefix="uu-recovery-", dir=LOCAL_TMP) as temporary:
            device = uuid.uuid4().hex[:16]
            directory = Path(temporary) / "cleanup"
            directory.mkdir(mode=0o700)
            record = str(uuid.uuid4())
            path = directory / (hashlib.sha256(device.encode()).hexdigest() + ".json")
            path.write_text(json.dumps(dict(version=1, device_id=device, records=[dict(
                record_id=record, owner=str(uuid.uuid4()), scope="b" * 64, started_at_ms=1,
                session_id=9, created_at_ms=123)])))
            path.chmod(0o600)
            before = path.read_bytes()
            runtime = Path(LOCAL_TMP) / f"uu-headless-{os.geteuid()}"
            runtime.mkdir(mode=0o700, exist_ok=True)
            lock_path = runtime / (hashlib.sha256(device.encode()).hexdigest()[:20] + ".lock")
            lock = os.open(lock_path, os.O_CREAT | os.O_EXCL | os.O_RDWR, 0o600)
            environment = dict(os.environ, UU_HEADLESS_STATE_DIR=temporary)
            command = [str(FRONTEND), "cleanup", device, "--forget", record]
            try:
                fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
                blocked = subprocess.run(command, env=environment, capture_output=True, text=True, timeout=8)
                self.assertNotEqual(blocked.returncode, 0)
                self.assertIn("Connection is running", blocked.stderr)
                self.assertEqual(path.read_bytes(), before)
                fcntl.flock(lock, fcntl.LOCK_UN)
                result = subprocess.run(command, env=environment, capture_output=True, text=True, timeout=8)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertIs(json.loads(result.stdout)["remote_deleted"], False)
                self.assertEqual(json.loads(path.read_text())["records"], [])
            finally:
                os.close(lock)
                lock_path.unlink()

    def test_symlink_entry_resolves_its_installed_configuration(self):
        """Installing the short command elsewhere must not change the config root."""
        with tempfile.TemporaryDirectory(prefix="uu-target-", dir=LOCAL_TMP) as temporary:
            root = Path(temporary)
            (root / "app/bin").mkdir(parents=True)
            installed = root / "app/bin/uu-headless"
            shutil.copy2(FRONTEND, installed)
            (root / "app/config.json").write_text(json.dumps({"version": 2, "default": "pc", "targets": {
                "pc": {"device_id": "a" * 16}}}))
            entry = root / "uu"
            entry.symlink_to(installed)
            result = subprocess.run([str(entry), "targets", "--json"], capture_output=True, text=True, timeout=5)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(json.loads(result.stdout)[0]["target"], "pc")

    def test_gateway_configuration_is_rejected_before_contacting_a_device(self):
        """A previous gateway target cannot open its Windows intermediary."""
        with Endpoint() as endpoint, tempfile.TemporaryDirectory(prefix="uu-target-", dir=LOCAL_TMP) as temporary:
            config = Path(temporary) / "config.json"
            config.write_text(json.dumps({"version": 2, "default": "pc", "targets": {
                "pc": {"device_id": endpoint.device},
                "server": {"via": "pc", "ssh": {"host": "192.0.2.10", "user": "test"}}}}))
            result = self.run_cli("check", "server", "--config", str(config))
            self.assertNotEqual(result.returncode, 0)
            self.assertIs(json.loads(result.stdout)["ok"], False)
            self.assertIn("Only direct UU targets", result.stderr)
            self.assertEqual(endpoint.messages, [])

    def test_named_linux_target_queries_its_own_device(self):
        """Two registered devices use different IPC endpoints without a gateway."""
        with Endpoint() as windows, Endpoint() as linux, tempfile.TemporaryDirectory(prefix="uu-target-", dir=LOCAL_TMP) as temporary:
            config = Path(temporary) / "config.json"
            config.write_text(json.dumps({"version": 2, "default": "windows", "targets": {
                "windows": {"device_id": windows.device}, "linux": {"device_id": linux.device}}}))
            result = self.run_cli("check", "linux", "--config", str(config))
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(json.loads(result.stdout)["device_id"], linux.device)
            self.assertEqual(linux.messages, ["Ping", "List"])
            self.assertEqual(windows.messages, [])

    def test_direct_target_check_does_not_open_a_remote_shell(self):
        """The terminal-service probe lists metadata; it never sends Open."""
        with Endpoint() as endpoint, tempfile.TemporaryDirectory(prefix="uu-target-", dir=LOCAL_TMP) as temporary:
            config = Path(temporary) / "config.json"
            config.write_text(json.dumps({"version": 2, "default": "pc", "targets": {
                "pc": {"device_id": endpoint.device}}}))
            result = self.run_cli("check", "pc", "--config", str(config))
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(json.loads(result.stdout)["kind"], "terminal-service")
            self.assertEqual(endpoint.messages, ["Ping", "List"])
            self.assertIsNone(endpoint.error)

    def test_explicit_device_id_is_usable_with_invalid_alias_configuration(self):
        """A discovered UU ID can be used without setting up aliases first."""
        with Endpoint() as endpoint, tempfile.TemporaryDirectory(prefix="uu-target-", dir=LOCAL_TMP) as temporary:
            config = Path(temporary) / "config.json"
            config.write_text("invalid alias configuration")
            result = self.run_cli("check", endpoint.device, "--config", str(config))
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(endpoint.messages, ["Ping", "List"])

    def test_unconfigured_direct_linux_does_not_fall_back_to_windows_ssh(self):
        """Obsolete SSH fields never create a Linux alias or contact Windows."""
        with Endpoint() as endpoint, tempfile.TemporaryDirectory(prefix="uu-target-", dir=LOCAL_TMP) as temporary:
            config = Path(temporary) / "config.json"
            config.write_text(json.dumps({"uu_device_id": endpoint.device, "ssh_host": "192.0.2.10",
                                          "ssh_user": "test", "ssh_port": 22}))
            result = self.run_cli("check", "linux", "--config", str(config))
            self.assertNotEqual(result.returncode, 0)
            self.assertIs(json.loads(result.stdout)["ok"], False)
            self.assertEqual(endpoint.messages, [], "must fail before connecting to the Windows gateway")

    def test_flat_config_lists_only_the_direct_device_and_rejects_ssh_entry(self):
        """Retiring old fields changes neither the saved file nor the destination."""
        with Endpoint() as endpoint, tempfile.TemporaryDirectory(prefix="uu-target-", dir=LOCAL_TMP) as temporary:
            config = Path(temporary) / "config.json"
            config.write_text(json.dumps({"uu_device_id": endpoint.device,"ssh_host":"192.0.2.10","ssh_user":"test"}))
            before = config.read_bytes()
            result = self.run_cli("targets", "--config", str(config), "--json")
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(json.loads(result.stdout), [{"target":"windows","device_id":endpoint.device,"default":True}])
            self.assertEqual(config.read_bytes(), before)
            removed = self.run_cli("ssh", "--device", endpoint.device)
            self.assertNotEqual(removed.returncode, 0)
            self.assertIn("SSH gateway entry removed", removed.stderr)
            self.assertEqual(endpoint.messages, [])

    def test_disconnect_uses_existing_ipc_without_starting_another_connection(self):
        """The stop command talks only to the existing local fake endpoint."""
        with Endpoint() as endpoint:
            result = self.run_cli("disconnect", endpoint.device)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIs(json.loads(result.stdout)["disconnected"], True)
            self.assertEqual(endpoint.messages, ["Ping", "Disconnect"])

    def test_disconnect_absent_connection_does_not_require_a_backend_or_login(self):
        """An already stopped connection is a no-op, not a fresh UU connection."""
        device = uuid.uuid4().hex[:16]
        key = hashlib.sha256(device.encode()).hexdigest()[:20]
        lock = Path(LOCAL_TMP) / f"uu-headless-{os.geteuid()}" / (key + ".lock")
        try:
            with tempfile.TemporaryDirectory(prefix="uu-stop-", dir=LOCAL_TMP) as temporary:
                root = Path(temporary)
                (root / "bin").mkdir()
                executable = root / "bin/uu-headless"
                shutil.copy2(FRONTEND, executable)
                result = subprocess.run([str(executable), "disconnect", device],
                                        capture_output=True, text=True, timeout=5)
                self.assertEqual(result.returncode, 0, result.stderr)
                report = json.loads(result.stdout)
                self.assertIs(report["already_stopped"], True)
                self.assertIsNone(report["cleanup_confirmed"])
        finally:
            lock.unlink(missing_ok=True)

    def test_device_discovery_ignores_connection_config_and_uses_readonly_mode(self):
        """The platform login source launches discovery only; all account data is synthetic."""
        with tempfile.TemporaryDirectory(prefix="uu-discovery-", dir=LOCAL_TMP) as temporary:
            root = Path(temporary)
            (root / "bin").mkdir()
            installed = root / "bin/uu-headless"
            shutil.copy2(FRONTEND, installed)
            (root / "config.json").write_text("invalid routing configuration")
            environment = os.environ.copy()
            environment.pop("UU_HEADLESS_AUTH_CONFIG", None)
            if sys.platform == "darwin":
                helper = root / "bin/uu-headless-login"
                arguments = "sys.argv[2:]"
            else:
                helper = root / "bin/uuremote-viewer"
                arguments = "sys.argv[1:]"
                auth = root / "auth.json"
                auth.write_text(json.dumps(dict(user_id="synthetic", device_id="a" * 16,
                                                client_id="synthetic", token="synthetic", csrf="synthetic")))
                auth.chmod(0o600)
                environment["UU_HEADLESS_AUTH_CONFIG"] = str(auth)
            helper.write_text('#!/usr/bin/python3\nimport json,sys\nassert ' + arguments + ' == ["device-list-json"]\nprint(json.dumps([{"id":"a"*16,"name":"PC","online":True}]))\n')
            helper.chmod(0o700)
            result = subprocess.run([str(installed), "devices", "--json"], env=environment,
                                    capture_output=True, text=True, timeout=5)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(json.loads(result.stdout)[0]["name"], "PC")


if __name__ == "__main__":
    unittest.main()
