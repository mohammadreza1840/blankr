#!/usr/bin/env bash
# cargo, with this project's libraries kept inside the project:
#   scripts/cargo.sh test --workspace
#   scripts/cargo.sh fetch --locked      downloads everything, for building offline later
set -euo pipefail
. "$(dirname "$0")/cargo-env.sh"
exec cargo "$@"
