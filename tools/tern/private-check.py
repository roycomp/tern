#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
# Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)
"""Keeps private details out of what is pushed: the repository is public.

    tools/tern/private-check.py install        make git run it before every push (this clone)
    tools/tern/private-check.py range A..B     check commits (any arguments of git rev-list)
    tools/tern/private-check.py hook           git's pre-push hook: the refs on standard input

Looked at: each new commit's message, author and committer, the lines it adds, the paths it
adds, and a new tag's message. Looked for:

- the values of build-options (keys, addresses), of six characters or more;
- the regular expressions in docs/private-terms.txt, one a line, "#" for a comment: names,
  addresses, hosts, equipment, words that say where the user is. The file is ignored by git;
- private keys, e-mail addresses that aren't no-reply ones, and the paths that never belong
  in the repository (PATHS).

A finding stops the push. It is told by its commit, its file and the rule's line number,
never by its text, so nothing private lands in a terminal's log. Without docs/private-terms.txt
nothing can be vouched for, so the push stops too. Pictures and other binary files aren't
read: only their paths are.
"""
import os
import re
import subprocess
import sys

ROOT = os.path.realpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))
TERMS = "docs/private-terms.txt"
OPTIONS = "build-options"
PATHS = re.compile(r"^(docs/private|docs/logs/|build-options$|\.libreelec/|\.work/|"
                   r"\.claude/settings\.local\.json$)|(^|/)(\.env|id_(rsa|ed25519|ecdsa))$")
GENERIC = (
    ("a private key", re.compile(r"-----BEGIN [A-Z ]*PRIVATE KEY")),
    ("an e-mail address", re.compile(
        r"[\w.+-]+@(gmail|googlemail|outlook|hotmail|live|icloud|me|yahoo|proton|protonmail)"
        r"\.[a-z]{2,}", re.I)),
)
IDENTITY = re.compile(r"<([^<>]*@users\.noreply\.github\.com|noreply@github\.com)>$")
ZERO = re.compile(r"^0+$")


class Unusable(Exception):
    """The check can't be made."""


def git(*args, root=ROOT):
    r = subprocess.run(["git", "-C", root, *args], capture_output=True)
    if r.returncode != 0:
        raise Unusable("git %s: %s" % (args[0], r.stderr.decode("utf-8", "replace").strip()))
    return r.stdout.decode("utf-8", "replace")


def rules(root=ROOT):
    """[(name, test of a line)]"""
    out = [(name, p.search) for name, p in GENERIC]
    try:
        with open(os.path.join(root, TERMS), encoding="utf-8") as f:
            lines = f.read().splitlines()
    except OSError:
        raise Unusable("%s is missing: nothing can be vouched for" % TERMS) from None
    terms = 0
    for n, line in enumerate(lines, 1):
        if line.strip() and not line.startswith("#"):
            try:
                out.append(("%s line %d" % (TERMS, n), re.compile(line.strip()).search))
            except re.error:
                raise Unusable("%s line %d is no regular expression" % (TERMS, n)) from None
            terms += 1
    if not terms:
        raise Unusable("%s has no terms" % TERMS)
    try:
        with open(os.path.join(root, OPTIONS), encoding="utf-8") as f:
            text = f.read()
    except FileNotFoundError:
        text = ""
    for m in re.finditer(r"^\s*(?:export\s+)?(\w+)=(.*)$", text, re.M):
        value = m.group(2).strip().strip("\"'")
        if len(value) >= 6:
            out.append(("the value of %s" % m.group(1), lambda s, v=value: v in s))
    return out


def check(revs, root=ROOT):
    """The findings in the commits `git rev-list revs` names."""
    tests = rules(root)
    found = []

    def look(line, where):
        for name, test in tests:
            if test(line):
                found.append("%s: %s" % (where, name))

    commits = git("rev-list", *revs, "--", root=root).split()
    for c in commits:
        short = c[:9]
        who, message = git("show", "-s", "--format=%an <%ae>%n%cn <%ce>%x00%B", c,
                           root=root).split("\0", 1)
        for line in who.splitlines():
            look(line, "%s author" % short)
            if not IDENTITY.search(line):
                found.append("%s author: not a no-reply address" % short)
        for line in message.splitlines():
            look(line, "%s message" % short)
        for path in git("diff-tree", "-r", "-m", "--root", "--no-commit-id", "--name-only",
                        "--diff-filter=d", "-z", c, root=root).split("\0"):
            if path and PATHS.search(path):
                found.append("%s: %s must not be in the repository" % (short, path))
            look(path, "%s path" % short)
        path, header = "?", False
        for line in git("diff-tree", "-p", "-m", "--root", "--no-commit-id", "--no-color",
                        "--no-ext-diff", "--no-textconv", "-U0", c, root=root).split("\n"):
            if line.startswith("diff --git "):
                header = True
            elif line.startswith("@@"):
                header = False
            elif header and line.startswith("+++ "):
                path = line[6:]
            elif not header and line.startswith("+"):
                look(line[1:], "%s %s" % (short, path))
    return len(commits), sorted(set(found))


def check_tag(oid, root=ROOT):
    """A tag object's own text."""
    if git("cat-file", "-t", oid, root=root).strip() != "tag":
        return []
    text = git("cat-file", "tag", oid, root=root)
    found = ["tag: %s" % name for line in text.splitlines()
             for name, test in rules(root) if test(line)]
    tagger = re.search(r"^tagger (.*>)", text, re.M)
    if tagger and not IDENTITY.search(tagger.group(1)):
        found.append("tag: not a no-reply address")
    return found


def hook(stream, root=ROOT):
    total, found = 0, []
    for line in stream:
        words = line.split()
        if len(words) != 4 or ZERO.match(words[1]):      # nothing, or a ref removed
            continue
        name, oid = words[0], words[1]
        for rule, test in rules(root):
            if test(name):
                found.append("the ref's name: %s" % rule)
        found += check_tag(oid, root)
        # all that no remote has as far as this clone knows
        n, f = check([oid, "--not", "--remotes"], root)
        total += n
        found += f
    return total, sorted(set(found))


def main(argv):
    try:
        if argv[1:] == ["install"]:
            path = os.path.join(ROOT, git("rev-parse", "--git-path", "hooks/pre-push").strip())
            line = 'exec python3 -I "$(git rev-parse --show-toplevel)/tools/tern/private-check.py" hook\n'
            if os.path.exists(path) and line not in open(path, encoding="utf-8").read():
                raise Unusable("%s is there already: add this to it: %s" % (path, line))
            rules()
            with open(path, "w", encoding="utf-8") as f:
                f.write("#!/bin/sh\n" + line)
            os.chmod(path, 0o755)
            print("private-check: git runs it before every push from this clone")
            return 0
        if argv[1:2] == ["range"] and len(argv) > 2:
            total, found = check(argv[2:])
        elif argv[1:2] == ["hook"]:
            total, found = hook(sys.stdin)
        else:
            print(__doc__, file=sys.stderr)
            return 2
    except Unusable as e:
        print("private-check: STOPPED: %s" % e, file=sys.stderr)
        return 1
    for f in found[:40]:
        print("private-check: %s" % f, file=sys.stderr)
    if found:
        print("private-check: STOPPED: %d findings in %d commits; nothing was pushed"
              % (len(found), total), file=sys.stderr)
        return 1
    print("private-check: OK: %d commits, nothing private found" % total, file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
