"""Public persistent creation over real local IPC, with UU replaced by a peer.

No shell or remote device is opened. The fixture checks feature negotiation,
creation acknowledgement, unsigned session ids, and machine-readable failures.
"""
import json
import socket
import subprocess
import unittest

from test_exec_cli import FRONTEND, Remote
from test_native_terminal import read_frame, write_frame


class SessionRemote(Remote):
    def __init__(self, supported=True, session_id=2147483650):
        super().__init__()
        self.supported = supported
        self.session_id = session_id

    def serve(self):
        try:
            while not self.stop.is_set():
                try:
                    connection, _ = self.listener.accept()
                except socket.timeout:
                    continue
                except OSError:
                    if self.stop.is_set():
                        return
                    raise
                with connection:
                    operation = read_frame(connection)
                    self.operations.append(operation)
                    if operation == 'Ping':
                        write_frame(connection, {'Pong': 1})
                    elif operation == 'Features':
                        write_frame(connection, {'Capabilities': {'session_create': self.supported}})
                    elif operation == 'Create':
                        write_frame(connection, {'Created': self.session_id})
                    else:
                        raise AssertionError('unexpected operation')
        except Exception as error:
            if not self.stop.is_set():
                self.error = type(error).__name__


class SessionCliTests(unittest.TestCase):
    def test_create_returns_a_persistent_unsigned_id_without_a_tty(self):
        """Creation uses the existing connection and does not attach or kill."""
        with SessionRemote() as remote:
            result = subprocess.run([str(FRONTEND), 'new', remote.device, '--json'],
                                    capture_output=True, text=True, timeout=10)
            value = json.loads(result.stdout)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertTrue(value['ok'])
            self.assertTrue(value['persistent'])
            self.assertEqual(value['session_id'], remote.session_id)
            self.assertEqual(remote.operations, ['Ping', 'Features', 'Create'])
            self.assertIsNone(remote.error)

    def test_old_broker_is_rejected_before_creating_any_session(self):
        """Feature rejection yields JSON and never sends Create to an old peer."""
        with SessionRemote(supported=False) as remote:
            result = subprocess.run([str(FRONTEND), 'new', remote.device, '--json'],
                                    capture_output=True, text=True, timeout=10)
            value = json.loads(result.stdout)
            self.assertNotEqual(result.returncode, 0)
            self.assertFalse(value['ok'])
            self.assertIsNone(value['session_id'])
            self.assertNotIn('Create', remote.operations)

    def test_missing_stable_identity_is_not_reported_as_success(self):
        """A zero/invalid id never becomes a persistent-session success reply."""
        with SessionRemote(session_id=0) as remote:
            result = subprocess.run([str(FRONTEND), 'new', remote.device, '--json'],
                                    capture_output=True, text=True, timeout=10)
            value = json.loads(result.stdout)
            self.assertNotEqual(result.returncode, 0)
            self.assertFalse(value['ok'])
            self.assertIsNone(value['session_id'])
