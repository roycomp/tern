---
name: team
description: Print a table of this project's subagents with their responsibility, model and effort. Only when the user types /team.
disable-model-invocation: true
allowed-tools: Bash(${CLAUDE_SKILL_DIR}/team.sh)
---

Reply with exactly the table below and nothing else: no introduction, no comment, no tool calls.

!`${CLAUDE_SKILL_DIR}/team.sh`
