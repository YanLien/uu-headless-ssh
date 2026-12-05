"""Public file commands over kernel IPC; replace only the remote UU service.

The fixture never touches a remote filesystem or login. It checks request
framing, literal paths, startup validation and cancellation acknowledgement.
"""
import json
import signal
import socket
import subprocess
import threading
import unittest
from pathlib import Path

from test_exec_cli import Remote, FRONTEND
from test_native_terminal import read_frame, write_frame


class FileRemote(Remote):
    def __init__(self, wait_for_cancel=False, fragment=False):
        super().__init__(fragment=fragment)
        self.wait_for_cancel = wait_for_cancel
        self.request = None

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
                    connection.settimeout(5)
                    first = read_frame(connection)
                    self.operations.append(first if isinstance(first, str) else 'request')
                    if first == 'Features':
                        write_frame(connection, {'Capabilities': {'protocol_version': 1, 'exec': True, 'files': True, 'remove_file': True}})
                        continue
                    if first == 'Ping':
                        write_frame(connection, {'Pong': 1})
                        continue
                    self.request = first['File']
                    self.executing.set()
                    if self.wait_for_cancel:
                        self.assert_close = read_frame(connection) == 'Close'
                        self.closed.set()
                        write_frame(connection, {'FileDone': {'ok': False, 'cancelled': True,
                            'cleanup_confirmed': True, 'entries': None, 'error': 'cancelled'}})
                    else:
                        write_frame(connection, {'FileDone': {'ok': True, 'cancelled': False,
                            'cleanup_confirmed': True, 'entries': [{'name': '雪.bin', 'size': 7, 'kind': 1}],
                            'error': None}})
        except Exception as error:
            if not self.stop.is_set():
                self.error = type(error).__name__


class FileCliTests(unittest.TestCase):
    def test_listing_uses_shared_ipc_without_opening_a_terminal(self):
        """Only File is sent; a directory query must not allocate a shell."""
        with FileRemote() as remote:
            child = subprocess.run([str(FRONTEND), 'ls', remote.device, 'C:\\Temp', '--json'],
                                   capture_output=True, text=True, timeout=10)
            value = json.loads(child.stdout)
            self.assertEqual(child.returncode, 0, child.stderr)
            self.assertEqual(value['entries'][0]['name'], '雪.bin')
            self.assertEqual(remote.request, {'operation': 'list', 'remote': 'C:\\Temp'})
            self.assertNotIn('OpenExec', remote.operations)
            self.assertIsNone(remote.error)

    def test_cancel_waits_for_file_cleanup_acknowledgement(self):
        """SIGTERM sends Close and returns 130 only after the remote ACK."""
        with FileRemote(wait_for_cancel=True) as remote:
            child = subprocess.Popen([str(FRONTEND), 'ls', remote.device, '/tmp', '--json'],
                                     stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
            try:
                self.assertTrue(remote.executing.wait(5))
                child.send_signal(signal.SIGTERM)
                output, error = child.communicate(timeout=10)
            finally:
                if child.poll() is None:
                    child.kill()
                    child.wait()
            value = json.loads(output)
            self.assertEqual(child.returncode, 130, error)
            self.assertTrue(value['cancelled'])
            self.assertTrue(value['cleanup_confirmed'])
            self.assertTrue(remote.assert_close)

    def test_missing_local_source_does_not_send_file_request(self):
        """Upload validates the source before connecting to or modifying a peer."""
        with FileRemote() as remote:
            child = subprocess.run([str(FRONTEND), 'put', remote.device,
                                    str(Path('/nonexistent-uu-file-source')), '/tmp/file', '--json'],
                                   capture_output=True, text=True, timeout=10)
            value = json.loads(child.stdout)
            self.assertNotEqual(child.returncode, 0)
            self.assertIsNone(value['cleanup_confirmed'])
            self.assertIsNone(remote.request)
