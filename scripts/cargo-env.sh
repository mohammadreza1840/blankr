# Sourced by the other scripts. Keeps the libraries Rust downloads inside this project, in
# .cargo-home/, so building needs nothing else from this computer than the Rust and Xcode
# tools. Build machines (CI) and anyone who has set CARGO_HOME keep their own.
if [[ -z "${CI:-}" && -z "${CARGO_HOME:-}" ]]; then
  CARGO_HOME="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/.cargo-home"
  export CARGO_HOME
fi
