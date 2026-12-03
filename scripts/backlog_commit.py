"""Select and validate a backlog runner turn against immutable Git trees."""

import json
import re
import subprocess
import sys


BACKLOG = "docs/BACKLOG.md"


def git(*args):
    return subprocess.check_output(["git", *args])


def selection(lines):
    for start, line in enumerate(lines):
        if line.startswith("- [ ] "):
            end = start + 1
            while end < len(lines) and lines[end].startswith((" ", "\t")):
                end += 1
            return start, end
    return None


def read_backlog(commit):
    return git("show", f"{commit}:{BACKLOG}").decode().splitlines()


def validate(before, after, claimed):
    if not re.fullmatch(r"[a-fA-F0-9]{4,64}", claimed) or (
        git("rev-parse", "--verify", claimed).decode().strip() != after
    ):
        sys.exit("reported commit does not identify the feature commit")
    if git("rev-list", "--parents", "-n1", after).decode().split() != [after, before]:
        sys.exit("expected one new nonmerge commit directly after the start of the turn")

    original = read_backlog(before)
    span = selection(original)
    if span is None:
        sys.exit("no unchecked backlog item in the starting commit")
    start, end = span
    remaining = read_backlog(after)
    if original[start] in remaining:
        sys.exit("selected item is still present in the feature commit")
    expected = original[:start] + original[end:]
    if [line for line in expected if line.strip()] != [line for line in remaining if line.strip()]:
        sys.exit("the backlog change must remove precisely the selected item and its continuations")

    month = git("show", "-s", "--format=%cs", after).decode().strip()[:7]
    accepted = {f".planning/log/{month}.md", ".planning/log/performance-log.md"}
    record = False
    paths = git("diff", "--no-renames", "--name-only", "-z", before, after, "--", ".planning/log/")
    for path in paths.decode().split("\0"):
        if not path.endswith(".md") or path == ".planning/log/README.md":
            continue
        old = git("show", f"{before}:{path}") if exists(before, path) else b""
        if not exists(after, path):
            sys.exit(f"feature commit deleted planning history: {path}")
        new = git("show", f"{after}:{path}")
        if not new.startswith(old):
            sys.exit(f"feature commit rewrote planning history: {path}")
        if path in accepted and new[len(old):].strip():
            record = True
    if not record:
        sys.exit("feature commit must append a record to the current monthly log or performance log")


def exists(commit, path):
    return subprocess.run(
        ["git", "cat-file", "-e", f"{commit}:{path}"], stderr=subprocess.DEVNULL
    ).returncode == 0


if __name__ == "__main__":
    if sys.argv[1] == "select":
        lines = read_backlog(sys.argv[2])
        span = selection(lines)
        if span:
            start, end = span
            print(json.dumps({"line": start + 1, "item": "\n".join(lines[start:end])}))
    elif sys.argv[1] == "verify":
        validate(*sys.argv[2:])
    else:
        sys.exit("expected select or verify")
