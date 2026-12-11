#!/usr/bin/env bash
set -euo pipefail

root="${1:-.}"

if [[ -n "${DOCS_CHECKER:-}" ]]; then
  checker="$DOCS_CHECKER"
else
  checker=""
  for candidate in \
    "$HOME/.agents/skills/project-docs-system/scripts/check-docs.sh" \
    "$HOME/.omp-ctl/skills/project-docs-system/scripts/check-docs.sh"
  do
    if [[ -f "$candidate" ]]; then
      checker="$candidate"
      break
    fi
  done
fi

if [[ -z "$checker" ]]; then
  printf 'docs checker not found; set DOCS_CHECKER to check-docs.sh\n' >&2
  exit 1
fi

exec bash "$checker" "$root"
