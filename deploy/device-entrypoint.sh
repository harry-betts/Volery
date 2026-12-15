#!/bin/sh
# Joins the account on first start (VOLERY_JOIN_CODE), then runs voleryd.
# voleryd starts sessiond, which keeps agents and terminals running.
set -eu
if [ ! -f "$VOLERY_HOME/state.json" ]; then
  if [ -z "${VOLERY_JOIN_CODE:-}" ]; then
    echo "Not joined yet: set VOLERY_JOIN_CODE to the code from the web app (Add device)." >&2
    exit 2
  fi
  voleryd join "$VOLERY_JOIN_CODE" --no-run
fi
exec voleryd run
