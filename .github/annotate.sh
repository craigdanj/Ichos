#!/usr/bin/env bash
# Runs a command and, if it fails, shows its errors as an annotation on the
# commit, so they can be read without opening the log.
#
#   bash .github/annotate.sh cargo test --workspace
set -uo pipefail

log=$(mktemp)
"$@" 2>&1 | tee "$log"
code=${PIPESTATUS[0]}

if [ "$code" -ne 0 ]; then
  # plain text, then each compiler error or failed test with what follows it
  errors=$(sed $'s/\x1b\\[[0-9;]*m//g' "$log" | tr -d '\r' |
    grep -E -A 9 '^error|panicked at|^test .*FAILED' | head -c 20000)
  # the runner's escapes for text on several lines
  errors=${errors:-"no error text found; see the log"}
  errors=${errors//'%'/%25}
  errors=${errors//$'\n'/%0A}
  echo "::error title=$1 ${2:-} on ${RUNNER_OS:-this machine}::$errors"
fi
exit "$code"
