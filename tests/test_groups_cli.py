"""Public connection/session/terminal commands over real kernel IPC.

Only the broker is substituted. No remote shell or login is accessed; the
fixture checks nested selectors, feature guards, replies and literal names.
"""
import json
from pathlib import Path
import socket
import subprocess
import tempfile
import unittest

from test_exec_cli import FRONTEND, Remote
from test_native_terminal import read_frame, write_frame


class GroupRemote(Remote):
    def __init__(self, supported=True):
        super().__init__()
        self.supported = supported
        self.groups = {}
        self.next_id = 2147483650
        self.requests = []
        self.attachment = None

    def reply(self, request):
        operation = request['operation']
        name = request.get('name')
        if operation == 'session_new':
            self.groups[name] = []
            return {'ok': True, 'session': {'name': name, 'id': 'fixture-' + name}}
        if operation == 'session_list':
            return [{'name': name, 'id': 'fixture-' + name, 'terminal_count': len(ids)}
                    for name, ids in sorted(self.groups.items())]
        if operation == 'terminal_new':
            identity = self.next_id
            self.next_id += 1
            self.groups[name].append(identity)
            return {'ok': True, 'session': name, 'terminal_id': identity, 'persistent': True}
        if operation == 'terminal_list':
            return [{'terminal_id': identity, 'state': 'running', 'shell': 'powershell'}
                    for identity in self.groups[name]]
        if operation == 'session_close':
            identities = self.groups.pop(name)
            return {'ok': True, 'session': name, 'closed': identities, 'session_closed': True}
        if operation == 'terminal_close':
            if any(identity not in self.groups[name] for identity in request['ids']):
                return None
            self.groups[name] = [identity for identity in self.groups[name] if identity not in request['ids']]
            return {'ok': True, 'session': name, 'closed': request['ids'], 'session_closed': False}
        raise AssertionError('unexpected group operation')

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
                    first = read_frame(connection)
                    self.operations.append(first)
                    if first == 'Ping':
                        write_frame(connection, {'Pong': 1})
                    elif first == 'Features':
                        write_frame(connection, {'Capabilities': {'session_groups': self.supported,
                                                                  'connection_session': self.supported, 'terminal_names': getattr(self, 'names_supported', False)}})
                    elif first == 'Connect':
                        write_frame(connection, 'Connected')
                    elif isinstance(first, dict) and 'Group' in first:
                        self.requests.append(first['Group'])
                        result = self.reply(first['Group'])
                        write_frame(connection, {'GroupResult': result} if result is not None
                                    else {'Failure': 'Terminal does not belong to this session'})
                    elif isinstance(first, dict) and 'AttachNamedTerminal' in first:
                        self.attachment = first['AttachNamedTerminal']
                        write_frame(connection, {'Failure': 'fixture rejects before attachment'})
                    elif isinstance(first, dict) and 'AttachTerminal' in first:
                        self.attachment = first['AttachTerminal']
                        write_frame(connection, {'Failure': 'fixture rejects before attachment'})
                    else:
                        raise AssertionError('unexpected ungrouped operation')
        except Exception as error:
            if not self.stop.is_set():
                self.error = type(error).__name__


class GroupCliTests(unittest.TestCase):
    def invoke(self, remote, *arguments):
        result = subprocess.run([str(FRONTEND), *arguments], capture_output=True,
                                text=True, timeout=10)
        return result, json.loads(result.stdout)

    def test_connect_establishes_transport_without_creating_a_terminal(self):
        """Connect acknowledges the transport and sends no terminal/group open."""
        with GroupRemote() as remote:
            result, value = self.invoke(remote, 'connect', remote.device, '--json')
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertTrue(value['connected'])
            self.assertEqual(remote.operations, ['Ping', 'Features', 'Connect'])

    def test_connect_resolves_devices_without_platform_names(self):
        """Select the sole alias, require a choice for two, and respect explicit overrides."""
        with GroupRemote() as remote, tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'targets.json'
            options = ['--config', str(path), '--json']
            config = {'version': 2, 'targets': {'office': {'device_id': remote.device}}}
            path.write_text(json.dumps(config))
            result, value = self.invoke(remote, 'connect', *options)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(value['target'], 'office')
            self.assertEqual(json.loads(path.read_text()), config)

            config['targets']['lab'] = {'device_id': 'b' * 16}
            path.write_text(json.dumps(config))
            result, value = self.invoke(remote, 'connect', *options)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn('lab, office', value['error'])
            self.assertEqual(remote.operations.count('Connect'), 1)

            config['default'] = 'lab'
            path.write_text(json.dumps(config))
            result, value = self.invoke(remote, 'connect', 'office', *options)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(value['device_id'], remote.device)

    def test_multiple_sessions_each_have_multiple_terminal_selectors(self):
        """Nested commands keep the device, session name and terminal id separate."""
        with GroupRemote() as remote:
            for name in ['dev', 'build']:
                result, _ = self.invoke(remote, 'session', 'new', remote.device, name, '--json')
                self.assertEqual(result.returncode, 0, result.stderr)
                for _ in range(2):
                    result, value = self.invoke(remote, 'terminal', 'new', remote.device, name, '--json')
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertEqual(value['session'], name)
                    self.assertGreater(value['terminal_id'], 2147483647)
            result, value = self.invoke(remote, 'sessions', remote.device, '--json')
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual({row['name']: row['terminal_count'] for row in value}, {'dev': 2, 'build': 2})
            result, value = self.invoke(remote, 'terminal', 'list', remote.device, 'dev', '--json')
            self.assertEqual([row['terminal_id'] for row in value], remote.groups['dev'])
            self.assertIsNone(remote.error)

    def test_closing_a_session_preserves_the_other_group(self):
        """Session close targets a name; terminal close keeps its parent session."""
        with GroupRemote() as remote:
            remote.groups = {'dev': [9, 10], 'build': [11, 12]}
            result, value = self.invoke(remote, 'terminal', 'close', remote.device, 'dev', '11', '--json')
            self.assertNotEqual(result.returncode, 0)
            self.assertFalse(value['ok'])
            self.assertEqual(remote.groups['build'], [11, 12])
            result, _ = self.invoke(remote, 'terminal', 'close', remote.device, 'dev', '9', '--json')
            self.assertEqual(result.returncode, 0)
            self.assertEqual(remote.groups['dev'], [10])
            result, _ = self.invoke(remote, 'session', 'close', remote.device, 'dev', '--json')
            self.assertEqual(result.returncode, 0)
            self.assertEqual(remote.groups, {'build': [11, 12]})

    def test_group_attachment_reaches_the_group_aware_client(self):
        """The foreground sends both selectors before any TTY/input handling."""
        with GroupRemote() as remote:
            result = subprocess.run([str(FRONTEND), 'terminal', 'attach', remote.device, 'dev', '9'],
                                    capture_output=True, text=True, timeout=10)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(remote.attachment['name'], 'dev')
            self.assertEqual(remote.attachment['terminal_id'], 9)
            self.assertIsNone(remote.error)

    def test_unsupported_broker_and_unsafe_names_create_no_group(self):
        """Feature and syntax checks fail before allocating remote resources."""
        with GroupRemote(supported=False) as remote:
            result, value = self.invoke(remote, 'session', 'new', remote.device, 'dev', '--json')
            self.assertNotEqual(result.returncode, 0)
            self.assertFalse(value['ok'])
            self.assertEqual(remote.requests, [])
        with GroupRemote() as remote:
            result = subprocess.run([str(FRONTEND), 'session', 'new', remote.device, '../dev'],
                                    capture_output=True, text=True, timeout=10)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(remote.operations, [])
