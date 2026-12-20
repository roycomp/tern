#!/bin/sh
# SPDX-License-Identifier: MIT
# Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)
# Prints the project's subagents (.claude/agents/*.md) as a Markdown table, read from their
# frontmatter. The responsibility is the description's first clause, without its parentheses.
cd "$(dirname "$0")/../../agents" || exit 1

echo '| Agent | Responsibility | Model | Effort |'
echo '|---|---|---|---|'
for f in *.md; do
  awk '
    /^---[ \t]*$/ { if (++fence == 2) exit; next }
    fence == 1 && match($0, /^[a-z]+:[ \t]*/) {
      key = substr($0, 1, index($0, ":") - 1)
      value = substr($0, RLENGTH + 1)
      gsub(/^"|"[ \t]*$/, "", value)
      field[key] = value
    }
    END {
      does = field["description"]
      gsub(/ \([^)]*\)/, "", does)
      sub(/[:;.]( .*)?$/, "", does)
      gsub(/\|/, "\\|", does)
      printf "| %s | %s | %s | %s |\n", field["name"], does,
        field["model"] ? field["model"] : "inherit",
        field["effort"] ? field["effort"] : "inherit"
    }' "$f"
done
