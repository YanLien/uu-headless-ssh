"""Named terminal selectors over installed binaries and real local sockets.

The broker is replaced. Tests check complete CLI addressing and copyable output;
they neither open a remote shell nor access login or terminal contents.
"""
import json
import shlex
import subprocess
import unittest

from test_exec_cli import FRONTEND
from test_groups_cli import GroupRemote


class NamedRemote(GroupRemote):
    def __init__(self, supported=True):
        super().__init__()
        self.names_supported = supported
        self.labels = {}

    def reply(self, request):
        operation = request['operation']
        session = request.get('name')
        if operation == 'session_new':
            self.labels[session] = {}
        elif operation == 'terminal_new':
            label = request.get('terminal_name') or f'terminal-{self.next_id}'
            if label in self.labels[session]:
                return None
            result = super().reply(request)
            self.labels[session][label] = result['terminal_id']
            return dict(result, name=label)
        elif operation == 'terminal_list':
            rows = super().reply(request)
            names = {identity: label for label, identity in self.labels[session].items()}
            return [dict(row, name=names[row['terminal_id']]) for row in rows]
        elif operation == 'terminal_close_selected':
            identities = []
            for selector in request['terminals']:
                identity = int(selector) if selector.isascii() and selector.isdigit() else self.labels[session].get(selector)
                if identity not in self.groups[session]:
                    return None
                identities.append(identity)
            result = super().reply({'operation': 'terminal_close', 'name': session, 'ids': identities})
            self.labels[session] = {label: identity for label, identity in self.labels[session].items()
                                    if identity not in identities}
            return result
        return super().reply(request)


class NamedTerminalCliTests(unittest.TestCase):
    def invoke(self, *arguments):
        return subprocess.run([str(FRONTEND), *arguments], capture_output=True, text=True, timeout=10)

    def prepare(self, remote):
        result = self.invoke('session', 'new', remote.device, 'dev', '--json')
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_named_creation_prints_both_identity_and_a_copyable_attach_command(self):
        """A Unicode label survives CLI -> IPC -> presentation without quoting loss."""
        with NamedRemote() as remote:
            self.prepare(remote)
            result = self.invoke('terminal', 'new', remote.device, 'dev', '日志')
            self.assertEqual(result.returncode, 0, result.stderr)
            identity = remote.labels['dev']['日志']
            self.assertIn(str(identity), result.stdout)
            command = next(line.removeprefix('Attach: ') for line in result.stdout.splitlines()
                           if line.startswith('Attach: '))
            self.assertEqual(shlex.split(command), ['uu', 'terminal', 'attach', remote.device, 'dev', '日志'])
            listed = self.invoke('terminal', 'list', remote.device, 'dev')
            self.assertIn('NAME', listed.stdout)
            self.assertIn('日志', listed.stdout)
            self.assertIn(str(identity), listed.stdout)

    def test_name_and_numeric_id_choose_the_group_aware_foreground_paths(self):
        """Name uses the new IPC; numeric id retains the compatible existing IPC."""
        with NamedRemote() as remote:
            self.prepare(remote)
            created = self.invoke('terminal', 'new', remote.device, 'dev', 'api', '--json')
            value = json.loads(created.stdout)
            self.assertEqual(value['name'], 'api')
            self.assertEqual(value['session'], 'dev')
            named = self.invoke('terminal', 'attach', remote.device, 'dev', 'api')
            self.assertNotEqual(named.returncode, 0)  # Fixture deliberately rejects before TTY.
            self.assertEqual(remote.attachment['name'], 'dev')
            self.assertEqual(remote.attachment['terminal'], 'api')
            numeric = self.invoke('terminal', 'attach', remote.device, 'dev', str(value['terminal_id']))
            self.assertNotEqual(numeric.returncode, 0)
            self.assertEqual(remote.attachment['terminal_id'], value['terminal_id'])
            self.assertIsNone(remote.error)

    def test_duplicate_name_and_named_close_preserve_the_other_terminal(self):
        """The duplicate cannot allocate an extra id, and close forwards a scoped selector."""
        with NamedRemote() as remote:
            self.prepare(remote)
            for name in ['api', 'logs']:
                result = self.invoke('terminal', 'new', remote.device, 'dev', name, '--json')
                self.assertEqual(result.returncode, 0, result.stderr)
            before = remote.groups['dev'].copy()
            duplicate = self.invoke('terminal', 'new', remote.device, 'dev', 'api', '--json')
            self.assertNotEqual(duplicate.returncode, 0)
            self.assertEqual(remote.groups['dev'], before)
            closed = self.invoke('terminal', 'close', remote.device, 'dev', 'api', '--json')
            self.assertEqual(closed.returncode, 0, closed.stderr)
            self.assertEqual(remote.groups['dev'], [remote.labels['dev']['logs']])

    def test_unnamed_creation_keeps_id_stdout_and_prints_an_attach_hint(self):
        """The original command stays script-compatible and guides terminal users."""
        with NamedRemote() as remote:
            self.prepare(remote)
            result = self.invoke('terminal', 'new', remote.device, 'dev')
            self.assertEqual(result.returncode, 0, result.stderr)
            identity = int(result.stdout.strip())
            self.assertIn(f'terminal-{identity}', result.stderr)
            command = next(line.removeprefix('Attach: ') for line in result.stderr.splitlines()
                           if line.startswith('Attach: '))
            self.assertEqual(shlex.split(command), ['uu', 'terminal', 'attach', remote.device,
                                                   'dev', f'terminal-{identity}'])

    def test_old_broker_keeps_numeric_usage_and_rejects_names_before_creation(self):
        """Unsupported named creation must not interrupt an existing numeric workflow."""
        with NamedRemote(supported=False) as remote:
            self.prepare(remote)
            previous = len(remote.requests)
            rejected = self.invoke('terminal', 'new', remote.device, 'dev', 'api', '--json')
            self.assertNotEqual(rejected.returncode, 0)
            self.assertEqual(len(remote.requests), previous)
            created = self.invoke('terminal', 'new', remote.device, 'dev', '--json')
            self.assertEqual(created.returncode, 0, created.stderr)
            self.assertGreater(json.loads(created.stdout)['terminal_id'], 0)
