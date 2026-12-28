#!/bin/bash
# Start a check's wheeld: `check-wheeld.sh <wheeld> [args...]`. The usage fixture with no accounts
# keeps it off the Claude logins in the login Keychain. exec keeps `$!` wheeld's own pid.
bin=$1
shift
exec "$bin" "$@" --usage-fixture "$(cd "$(dirname "$0")/.." && pwd)/.claude/skills/project-verify/tools/no-usage.json"
