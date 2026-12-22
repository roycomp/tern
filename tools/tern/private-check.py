#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
# Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)
"""Keeps private details out of what is pushed: the repository is public.

    tools/tern/private-check.py install        make git run it before every push (this clone)
    tools/tern/private-check.py range A..B     check commits (any arguments of git rev-list)
    tools/tern/private-check.py hook           git's pre-push hook: the refs on standard input

Looked at: each new commit's message, author and committer, the lines it adds, the paths it
adds, and a new tag's message. Looked for:

- the values of build-options (keys, addresses), of six characters or more, each word of a
  list and each host of an address too;
- the regular expressions in docs/private-terms.txt, one a line, "#" for a comment: names,
  addresses, hosts, equipment, words that say where the user is. The file is ignored by git;
- private keys, e-mail addresses other than no-reply and example ones, and the paths that
  never belong in the repository (PATHS).

A term broken over two lines is found too: each line is also looked at joined to the next.

A finding stops the push. It is told by its commit, its file and the rule's line number,
never by its text, so nothing private lands in a terminal's log. Without docs/private-terms.txt
nothing can be vouched for, so the push stops too. A binary file is searched for the terms and
values as they stand in it, which says nothing of what a picture shows or an archive holds: a
new one is named, for someone to look at, and doesn't stop the push.
"""
import os
import re
import shlex
import subprocess
import sys

ROOT = os.path.realpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))
TERMS = "docs/private-terms.txt"
OPTIONS = "build-options"
PATHS = re.compile(r"^(docs/private|docs/logs/|build-options$|\.libreelec/|\.work/|"
                   r"\.claude/settings\.local\.json$)|(^|/)(\.env|id_(rsa|ed25519|ecdsa))$")
GENERIC = (
    ("a private key", re.compile(r"-----BEGIN [A-Z ]*PRIVATE KEY")),
    # any but the reserved example domains, no-reply senders, git's own user, systemd's units,
    # a URL's user, .local hosts, and the projects whose authors Tern's files credit
    ("an e-mail address", re.compile(
        r"(?<![\w.+-])(?<!//)(?!git@|noreply@|[\w.+-]+@(?:[\w-]+\.)*(?:example\.(?:com|net|org)|example|"
        r"invalid|test|local|localhost|users\.noreply\.github\.com|"
        r"libreelec\.tv|openelec\.tv|raspberrypi\.com|raspberrypi\.org)(?![\w-]|\.\w)|"
        r"[\w.+-]+@[\w.-]*\.(?:service|socket|target|mount|timer|path|slice|device)\b)"
        r"[A-Za-z0-9][\w.+-]*@[A-Za-z0-9](?:[\w-]*\.)+[A-Za-z]{2,}", re.I)),
)
MARKS = re.compile(r"^[\s>#*/|;!\"'+-]+")       # what a wrapped line starts with: quote, comment, list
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
    for name, value in options(text):
        for v in sorted({value, *value.split(), *re.findall(r"://(?:[^/@\s]*@)?([^/:\s]+)", value)}):
            if len(v) >= 6 and v != "localhost":
                out.append(("the value of %s" % name, lambda s, v=v: v in s))
    return out


def options(text):
    """[(name, value)] of build-options, read as the shell reads its assignments."""
    lexer = shlex.shlex(text, posix=True, punctuation_chars=";&")
    lexer.whitespace_split, lexer.commenters = True, "#"
    try:
        words = list(lexer)
    except ValueError:
        raise Unusable("%s can't be read: a quote left open?" % OPTIONS) from None
    found = [w.split("=", 1) for w in words if re.match(r"\w+\+?=", w)]
    # a line that sets something and gave nothing here must not pass for one without a value
    for m in re.finditer(r"^\s*(?:export\s+)?(\w+)\+?=", text, re.M):
        if m.group(1) not in [n.rstrip("+") for n, _ in found]:
            raise Unusable("%s: %s can't be read" % (OPTIONS, m.group(1)))
    return [(n.rstrip("+"), v) for n, v in found]


def windows(lines):
    """Each line, and each joined to the next without the marks a wrapped line starts with."""
    last = None
    for line in lines:
        yield line
        if last is not None:
            yield last.rstrip() + " " + MARKS.sub("", line)
        last = line


def check(revs, root=ROOT):
    """The findings in the commits `git rev-list revs` names."""
    tests = rules(root)
    found, notes = [], []

    def look(line, where, binary=False):
        for name, test in tests[len(GENERIC):] if binary else tests:
            if test(line):
                found.append("%s: %s" % (where, name))

    def look_all(lines, where):
        binary = any("\0" in line or "\ufffd" in line for line in lines)
        for line in windows(lines):
            look(line, where, binary)
            if "\0" in line:                          # UTF-16
                look(line.replace("\0", ""), where)

    commits = git("rev-list", *revs, "--", root=root).split()
    for c in commits:
        short = c[:9]
        who, message = git("show", "-s", "--format=%an <%ae>%n%cn <%ce>%x00%B", c,
                           root=root).split("\0", 1)
        for line in who.splitlines():
            look(line, "%s author" % short)
            if not IDENTITY.search(line):
                found.append("%s author: not a no-reply address" % short)
        look_all(message.splitlines(), "%s message" % short)
        for path in git("diff-tree", "-r", "-m", "--root", "--no-commit-id", "--name-only",
                        "--diff-filter=d", "-z", c, root=root).split("\0"):
            if path and PATHS.search(path):
                found.append("%s: %s must not be in the repository" % (short, path))
            look(path, "%s path" % short)
        for line in git("diff-tree", "-r", "-m", "--root", "--no-commit-id", "--numstat",
                        "--diff-filter=AM", "-z", "--no-renames", c, root=root).split("\0"):
            if line.startswith("-\t-\t"):
                notes.append("%s: a binary file, look at it yourself: %s" % (short, line[4:]))
        path, header, added = "?", False, []
        for line in git("diff-tree", "-p", "-m", "--root", "--no-commit-id", "--no-color",
                        "--no-ext-diff", "--no-textconv", "--text", "-U0", c,
                        root=root).split("\n") + ["diff --git "]:
            if line.startswith("diff --git ") or line.startswith("@@") and header is False:
                look_all(added, "%s %s" % (short, path))
                added = []
            if line.startswith("diff --git "):
                header = True
            elif line.startswith("@@"):
                header = False
            elif header and line.startswith("+++ "):
                path = line[6:]
            elif not header and line.startswith("+"):
                added.append(line[1:])
    return len(commits), sorted(set(found)), sorted(set(notes))


def check_tag(oid, root=ROOT):
    """A tag object's own text."""
    if git("cat-file", "-t", oid, root=root).strip() != "tag":
        return []
    text = git("cat-file", "tag", oid, root=root)
    found = ["tag: %s" % name for line in windows(text.splitlines())
             for name, test in rules(root) if test(line)]
    tagger = re.search(r"^tagger (.*>)", text, re.M)
    if tagger and not IDENTITY.search(tagger.group(1)):
        found.append("tag: not a no-reply address")
    return found


def hook(stream, root=ROOT):
    total, found, notes = 0, [], []
    for line in stream:
        words = line.split()
        if len(words) != 4 or ZERO.match(words[1]):      # nothing, or a ref removed
            continue
        name, oid = words[0], words[1]
        for rule, test in rules(root):
            if test(name) or test(words[2]):
                found.append("the ref's name: %s" % rule)
        found += check_tag(oid, root)
        # all that no remote has as far as this clone knows
        n, f, b = check([oid, "--not", "--remotes"], root)
        total += n
        found += f
        notes += b
    return total, sorted(set(found)), sorted(set(notes))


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
            total, found, notes = check(argv[2:])
        elif argv[1:2] == ["hook"]:
            total, found, notes = hook(sys.stdin)
        else:
            print(__doc__, file=sys.stderr)
            return 2
    except Unusable as e:
        print("private-check: STOPPED: %s" % e, file=sys.stderr)
        return 1
    for f in notes[:40] + found[:40]:
        print("private-check: %s" % f, file=sys.stderr)
    if found:
        print("private-check: STOPPED: %d findings in %d commits; nothing was pushed"
              % (len(found), total), file=sys.stderr)
        return 1
    print("private-check: OK: %d commits, nothing private found" % total, file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
