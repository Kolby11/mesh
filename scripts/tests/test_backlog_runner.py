"""Regression coverage for the unattended runners using disposable Git repositories."""

import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest


SCRIPTS = Path(__file__).resolve().parents[1]
ITEM = "- [ ] Selected item\n  with a continuation\n"
OTHER = "- [ ] Other item\n"
LOG = ".planning/log/2026-02.md"
HISTORY = "Existing history\n"


class RunnerTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.env = dict(os.environ, GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1",
                        GIT_AUTHOR_DATE="2026-02-01T10:00:00Z", GIT_COMMITTER_DATE="2026-02-01T10:00:00Z")
        self.git("init", "-qb", "main")
        self.git("config", "user.name", "Runner Test")
        self.git("config", "user.email", "test@example.invalid")
        for path in SCRIPTS.iterdir():
            if path.is_file():
                (self.root / "scripts").mkdir(exist_ok=True)
                shutil.copy2(path, self.root / "scripts")
        self.write("docs/BACKLOG.md", ITEM + OTHER)
        self.write(LOG, HISTORY)
        self.before = self.commit()

    def git(self, *args):
        return subprocess.check_output(["git", *args], cwd=self.root, env=self.env, text=True).strip()

    def write(self, name, text):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)

    def commit(self):
        self.git("add", "-A")
        self.git("commit", "-qm", "test feature")
        return self.git("rev-parse", "HEAD")

    def verify(self, claimed=None):
        after = self.git("rev-parse", "HEAD")
        return subprocess.run([sys.executable, SCRIPTS / "backlog_commit.py", "verify", self.before,
                               after, claimed or after[:12]], cwd=self.root, capture_output=True, text=True)

    def test_exact_backlog_removal(self):
        for result in [ITEM + OTHER, ITEM + OTHER + "\n", "", OTHER.replace("Other", "Changed"), "  with a continuation\n" + OTHER,
                       ITEM.replace("[ ]", "[x]") + OTHER, OTHER + "- [ ] Renamed item\n"]:
            with self.subTest(result=result):
                self.git("reset", "--hard", self.before)
                self.write("docs/BACKLOG.md", result)
                self.write(LOG, HISTORY + "Feature record\n")
                self.commit()
                self.write("docs/BACKLOG.md", OTHER)
                self.assertNotEqual(self.verify().returncode, 0)

    def test_reported_commit_and_parent(self):
        self.write("docs/BACKLOG.md", OTHER)
        self.write(LOG, HISTORY + "Feature record\n")
        self.commit()
        self.assertEqual(self.verify().returncode, 0)
        self.assertNotEqual(self.verify(self.before).returncode, 0)
        self.write("extra", "another commit")
        self.commit()
        self.assertNotEqual(self.verify().returncode, 0)

    def test_log_evidence(self):
        for path, content in [(LOG, "replacement"), (LOG, None), (LOG, HISTORY + "\n"),
                              (".planning/log/README.md", "record"), (".planning/log/2025-11.md", "record"),
                              (".planning/log/performance-log.md", "Feature record\n")]:
            with self.subTest(path=path, content=content):
                self.git("reset", "--hard", self.before)
                self.write("docs/BACKLOG.md", OTHER)
                if content is None:
                    (self.root / path).unlink()
                else:
                    self.write(path, content)
                self.commit()
                self.assertEqual(self.verify().returncode == 0, path.endswith("performance-log.md"))

    def test_launchers_validate_before_recovery(self):
        for adapter in ["codex", "claude"]:
            for valid in [False, True]:
                with self.subTest(adapter=adapter, valid=valid):
                    self.git("reset", "--hard", self.before)
                    self.git("clean", "-fd")
                    result = self.launch(adapter, "--once", VALID=str(valid))
                    self.assertEqual(result.returncode == 0, valid, result.stderr)
                    self.assertEqual(self.git("rev-list", "--count", self.before + "..HEAD"), "2" if valid else "1")
                    self.assertEqual(self.git("status", "--short"), "" if valid else "?? leftover")

    def launch(self, adapter, *args, **options):
        self.write(".git/fake-agent", FAKE_AGENT)
        agent = self.root / ".git/fake-agent"
        agent.chmod(0o755)
        env = dict(self.env, ADAPTER=adapter, VALID="True", **{
            adapter.upper() + "_BIN": str(agent), adapter.upper() + "_WIFI_RECOVERY": "0"})
        env.update(options)
        return subprocess.run(["bash", f"scripts/{adapter}-backlog-runner.sh", *args],
                              cwd=self.root, env=env, text=True, capture_output=True, timeout=15)

    def test_claude_retries_usage_limit(self):
        result = self.launch("claude", "--once", RETRY="1", CLAUDE_USAGE_RETRY_SECONDS="1")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("usage limit detected", result.stderr)
        self.assertEqual((self.root / ".git/invocations").read_text().splitlines(), ["fresh", "fresh"])

    def test_codex_context_rollover(self):
        for usage, next_session in [(10, "resume"), (99, "fresh")]:
            with self.subTest(usage=usage):
                self.git("reset", "--hard", self.before)
                self.write(".git/invocations", "")
                self.write(".git/codex/sessions/local-thread.jsonl",
                           '{"type":"event_msg","payload":{"type":"token_count","info":'
                           '{"last_token_usage":{"total_tokens":%d},"model_context_window":100}}}\n' % usage)
                result = self.launch("codex", "--max-features", "2", CODEX_HOME=str(self.root / ".git/codex"),
                                     CODEX_CONTEXT_WINDOW_TOKENS="100", CODEX_CONTEXT_LEFT_PERCENT="20")
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual((self.root / ".git/invocations").read_text().splitlines(), ["fresh", next_session])



FAKE_AGENT = """#!/usr/bin/env python3
import json
import os
from pathlib import Path
import subprocess
import sys

calls = Path('.git/invocations')
retry = os.environ.get('RETRY') and not calls.exists()
with calls.open('a') as log:
    log.write(('resume' if 'resume' in sys.argv else 'fresh') + '\\n')
if retry:
    print(json.dumps({'type': 'result', 'is_error': True, 'result': 'rate limit reached'}))
    sys.exit(1)
backlog = Path('docs/BACKLOG.md')
lines = backlog.read_text().splitlines(keepends=True)
end = 2 if lines[0].startswith('- [ ] Selected item') else 1
assert ''.join(lines[:end]).rstrip() in sys.argv[-1]
backlog.write_text(''.join(lines[end:]))
with Path('.planning/log/2026-02.md').open('a') as log:
    log.write('Feature record\\n')
subprocess.run(['git', 'commit', '-qam', 'completed item'], check=True)
Path('leftover').touch()
ref = 'HEAD' if os.environ['VALID'] == 'True' else 'HEAD^'
commit = subprocess.check_output(['git', 'rev-parse', ref], text=True).strip()
response = {'status': 'complete', 'commit': commit, 'summary': 'done', 'tests': []}
if os.environ['ADAPTER'] == 'codex':
    print(json.dumps({'type': 'thread.started', 'thread_id': 'thread'}))
    print(json.dumps({'type': 'item.completed', 'item': {'type': 'agent_message', 'text': json.dumps(response)}}))
else:
    print(json.dumps({'type': 'result', 'structured_output': response}))
"""
