---
name: handoff
description: Write a short handover note so a fresh session (after /clear) picks up this work seamlessly. Only when the user types /handoff.
disable-model-invocation: true
---

Write the handover note for the next session to `docs/logs/handoff-next.md` (gitignored; overwrite
it). A SessionStart hook in `.claude/settings.json` gives it to the next session on `/clear` or a
new start, on screen and in Claude's context (at most 10,000 characters), then moves it to
`docs/logs/handoff-last.md`.

The note is for Claude, not the user. Short: at most about 40 lines, terse bullets, no prose, no
recap of what CLAUDE.md, memory or `docs/` already say. Keep every fact the next session would
otherwise lose. From this conversation only; don't read the journal, topics or logs to write it.

Sections, each left out when empty:

1. **State**: date; branch, HEAD's short hash, how many commits are unpushed; the image on the
   box (short hash) and the newest image in `target/`, if they differ; anything uncommitted.
2. **In flight**: agents or builds still running (what each does, its log path). They don't
   survive `/clear`, so say whether to resume the work or check what it left.
3. **Waiting on the user**: each open question, in a line, with my recommendation.
4. **Next**: the next steps in order, with exact files, commands and agent types.
5. **Decided this session**: user decisions and rules not yet in CLAUDE.md, memory or the docs,
   quoted where the wording matters.
6. **Pointers**: the few `file:line`, ADR or log paths the next session needs first.

Never write a secret (keys, passwords, tokens). Private details of the user's setup may go in,
since the file stays local, but only those the next steps need.

Then:
- Append a line to `docs/journal.md` with a shell append: `- <date>: handover note written
  (docs/logs/handoff-next.md).` Commit nothing else for it.
- Stop anything this session started that is still running (agents, background shells,
  containers), unless the note says it's to continue; say which.
- Reply in two lines: the note's path and line count, then "Type /clear: the note will be pasted
  into the new session." Don't print the note.
