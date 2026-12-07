#!/usr/bin/env bash

# Enable strict mode: exit immediately if a command fails or an unset variable is used
set -euo pipefail

# Get the full absolute directory of this script
SCRIPT_DIR="$(dirname "$(realpath "$0" 2>/dev/null || readlink -f "$0")")"
CLIPWIRE="${SCRIPT_DIR}/target/release/clipwire"

# Check if the binary exists and has execution permissions
if [[ ! -x "${CLIPWIRE}" ]]; then
  echo "Error: Binary not found or not executable at '${CLIPWIRE}'." >&2
  echo "Please compile the project first using 'cargo build --release'." >&2
  exit 1
fi

# Wait for 10 seconds before starting
sleep 10

# Execute clipwire safely with quotes
"${CLIPWIRE}" --join 192.168.1.26
