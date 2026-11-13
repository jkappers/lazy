#!/usr/bin/env bash
# Fill a running server with the demo account and the "Acme Robotics" demo organization.
# Start the server first (scripts/run-server.sh). Safe to run again.
#   scripts/seed-demo.sh [--server-url http://127.0.0.1:8080] [--setup-code CODE]
# Sign in as `demo` / `demo-account-pass`.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
exec cargo run -q -p lazy-server --profile fast -- seed-demo "$@"
