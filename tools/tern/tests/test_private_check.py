#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
# Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)
"""Tests tools/tern/private-check.py on repositories of its own, with git's real push.

    python3 -I -B tools/tern/tests/test_private_check.py
"""
import importlib.util
import os
import shutil
import subprocess
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
TOOL = os.path.join(HERE, "..", "private-check.py")
spec = importlib.util.spec_from_file_location("private_check", TOOL)
pc = importlib.util.module_from_spec(spec)
spec.loader.exec_module(pc)

ME = "1+someone@users.noreply.github.com"


class Push(unittest.TestCase):
    def setUp(self):
        self.top = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, self.top)
        self.repo = os.path.join(self.top, "repo")
        self.env = {**os.environ, "GIT_CONFIG_GLOBAL": "/dev/null", "GIT_CONFIG_SYSTEM": "/dev/null"}
        self.run_git("init", "-q", "--bare", os.path.join(self.top, "remote"), cwd=self.top)
        self.run_git("init", "-q", "-b", "main", self.repo, cwd=self.top)
        for k, v in (("user.name", "someone"), ("user.email", ME)):
            self.run_git("config", k, v)
        self.run_git("remote", "add", "origin", os.path.join(self.top, "remote"))
        os.makedirs(os.path.join(self.repo, "tools/tern"))
        shutil.copy(TOOL, os.path.join(self.repo, "tools/tern/private-check.py"))
        self.write("docs/private-terms.txt", "# a comment\n(?i)rosebud\n(?i)xanadu hall\n")
        self.write("build-options", 'export TERN_KEY="s3cretvalue"\nTERN_X=ab\n'
                   "TERN_C_KEY='with # inside' # a note\nTERN_D=plainvalue # a note\n"
                   'TERN_LIST="nfs://filer77/films smb://filer88/shows"\n')
        self.write(".gitignore", "/build-options\n/docs/private-terms.txt\n")
        self.commit("first")
        r = subprocess.run(["python3", "-I", "tools/tern/private-check.py", "install"],
                           cwd=self.repo, env=self.env, capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)

    def run_git(self, *args, cwd=None, ok=True):
        r = subprocess.run(["git", *args], cwd=cwd or self.repo, env=self.env,
                           capture_output=True, text=True)
        if ok:
            self.assertEqual(r.returncode, 0, r.stderr)
        return r

    def write(self, path, text):
        path = os.path.join(self.repo, path)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "w", encoding="utf-8") as f:
            f.write(text)

    def commit(self, message):
        self.run_git("add", "-A")
        self.run_git("commit", "-q", "--allow-empty", "-m", message)

    def push(self, *what):
        return self.run_git("push", "origin", *(what or ("main",)), ok=False)

    def stopped(self, *what, says=None):
        r = self.push(*what)
        self.assertNotEqual(r.returncode, 0, "it was pushed")
        self.assertIn("STOPPED", r.stderr)
        self.assertNotIn("rosebud", r.stderr.lower())
        self.assertNotIn("s3cretvalue", r.stderr)
        if says:
            self.assertIn(says, r.stderr)

    def test_clean_goes_through_and_old_commits_are_not_asked_again(self):
        self.assertEqual(self.push().returncode, 0)
        self.write("a", "nothing\n")
        self.commit("second")
        r = self.push()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("OK: 1 commits", r.stderr)

    def test_a_term_in_a_file_even_when_a_later_commit_removes_it(self):
        self.write("a", "x\n++ Rosebud\n")
        self.commit("second")
        self.write("a", "x\n")
        self.commit("third")
        self.stopped(says="private-terms.txt line 2")

    def test_a_term_in_a_message_a_path_a_branch_and_a_tag(self):
        self.push()
        self.run_git("tag", "-a", "v1", "-m", "Rosebud")
        self.stopped("v1", says="tag:")
        self.run_git("branch", "rosebud")
        self.stopped("rosebud", says="the ref's name")
        self.stopped("main:rosebud", says="the ref's name")
        self.write("rosebud.txt", "x\n")
        self.commit("second")
        self.stopped(says=" path")
        self.run_git("reset", "-q", "--hard", "HEAD~1")
        self.commit("about Rosebud")
        self.stopped(says=" message")

    def test_a_build_options_value(self):
        self.write("a", "key = s3cretvalue;\n")
        self.commit("second")
        self.stopped(says="the value of TERN_KEY")

    def test_values_with_a_comment_and_of_a_list(self):
        for text, says in (("with # inside", "TERN_C_KEY"), ("plainvalue", "TERN_D"),
                           ("smb://filer88/shows", "TERN_LIST"), ("on filer77.", "TERN_LIST")):
            self.write("a", text + "\n")
            self.commit("second")
            self.stopped(says="the value of " + says)
            self.run_git("reset", "-q", "--hard", "HEAD~1")
        self.write("build-options", 'TERN_KEY="left open\n')
        self.stopped(says="can't be read")

    def test_a_term_broken_over_two_lines(self):
        for text in ("at Xanadu\nHall today\n", "# at Xanadu\n#   Hall today\n", "> Xanadu  \n> hall\n"):
            self.write("a", text)
            self.commit("second")
            self.stopped(says="private-terms.txt line 3")
            self.run_git("reset", "-q", "--hard", "HEAD~1")
        self.commit("about it\n\nthat Xanadu\nHall")
        self.stopped(says=" message")
        # two files' lines are not one text
        self.run_git("reset", "-q", "--hard", "HEAD~1")
        self.write("a", "Xanadu\n")
        self.write("b", "Hall\n")
        self.commit("second")
        self.assertEqual(self.push().returncode, 0)

    def test_files_git_calls_binary(self):
        for data, attributes in ((b"x\0y\nRosebud\n", ""), ("Rosebud\n".encode("utf-16"), ""),
                                 (b"Rosebud\n", "a -diff\n")):
            self.write(".gitattributes", attributes)
            with open(os.path.join(self.repo, "a"), "wb") as f:
                f.write(data)
            self.commit("second")
            self.stopped(says="private-terms.txt line 2")
            self.run_git("reset", "-q", "--hard", "HEAD~1")
        with open(os.path.join(self.repo, "a.png"), "wb") as f:
            f.write(bytes(range(256)) * 40)
        self.commit("a picture")
        r = self.push()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("a binary file, look at it yourself: a.png", r.stderr)

    def test_addresses_that_are_nobodys(self):
        self.write("a", "a@example.org git@github.com:x/y noreply@anthropic.com getty@tty1.service\n"
                   "1+x@users.noreply.github.com u@nas.example\n"
                   "root@tern.local https://me@www.service.org/ dev@libreelec.tv\n")
        self.commit("second")
        r = self.push()
        self.assertEqual(r.returncode, 0, r.stderr)

    def test_private_paths_keys_and_addresses(self):
        for path, text, says in (
                ("docs/logs/x.md", "x\n", "must not be in the repository"),
                ("a", "-----BEGIN OPENSSH " + "PRIVATE KEY-----\n", "a private key"),
                ("a", "write to some.one@" + "gmail.com\n", "an e-mail address"),
                ("a", "<some.one@" + "mail.some-firm.co.uk>\n", "an e-mail address")):
            self.write(path, text)
            self.commit("second")
            self.stopped(says=says)
            self.run_git("reset", "-q", "--hard", "HEAD~1")

    def test_an_author_with_a_real_address(self):
        self.run_git("-c", "user.email=me@example.org", "commit", "-q", "--allow-empty", "-m", "x")
        self.stopped(says="not a no-reply address")

    def test_no_list_or_a_broken_one_stops_it(self):
        self.write("docs/private-terms.txt", "# nothing\n")
        self.stopped(says="has no terms")
        self.write("docs/private-terms.txt", "(\n")
        self.stopped(says="no regular expression")
        os.unlink(os.path.join(self.repo, "docs/private-terms.txt"))
        self.stopped(says="is missing")

    def test_another_hook_is_left_alone(self):
        path = os.path.join(self.repo, ".git/hooks/pre-push")
        with open(path, "w", encoding="utf-8") as f:
            f.write("#!/bin/sh\necho mine\n")
        r = subprocess.run(["python3", "-I", "tools/tern/private-check.py", "install"],
                           cwd=self.repo, env=self.env, capture_output=True, text=True)
        self.assertEqual(r.returncode, 1)
        with open(path, encoding="utf-8") as f:
            self.assertIn("echo mine", f.read())


if __name__ == "__main__":
    unittest.main()
