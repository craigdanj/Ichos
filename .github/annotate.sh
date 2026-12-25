#!/usr/bin/env bash
# Runs a command and, if it fails, shows its errors as annotations on the
# commit, so they can be read without opening the log.
#
#   bash .github/annotate.sh cargo test --workspace
set -uo pipefail

log=$(mktemp)
"$@" 2>&1 | tee "$log"
code=${PIPESTATUS[0]}

if [ "$code" -ne 0 ]; then
  # plain text; then each compiler error or panic with what follows it, in
  # pieces, since GitHub cuts an annotation off at 4 KB
  sed $'s/\x1b\\[[0-9;]*m//g' "$log" | tr -d '\r' |
    LC_ALL=C awk -v title="$1 ${2:-} on ${RUNNER_OS:-this machine}" '
      function flush() {
        if (text != "") print "::error title=" title "::" text
        text = ""
      }
      /^error|panicked at/ { left = 10 }
      left > 0 || /^test .*FAILED/ {
        left--
        gsub(/%/, "%25")
        if (length(text) + length($0) > 3500) flush()
        text = text substr($0, 1, 3000) "%0A"
        found = 1
      }
      END {
        if (!found) text = "no error text found; see the log"
        flush()
      }'
fi
exit "$code"
