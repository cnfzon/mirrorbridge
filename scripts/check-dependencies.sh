#!/usr/bin/env bash
# Checks the dependency rules of docs/architecture.md for the core crates.
# Development dependencies are ignored, because they are not part of the product.
set -euo pipefail

cd "$(dirname "$0")/.."

# "crate: every runtime or build dependency it may have"
rules=(
  "mirrorbridge-contracts:"
  "mirrorbridge-coord: mirrorbridge-contracts"
)

metadata=$(cargo metadata --no-deps --locked --format-version 1)
status=0
for rule in "${rules[@]}"; do
  crate=${rule%%:*}
  allowed=${rule#*:}
  # Fails if the crate is missing, so a rename cannot disable its rule.
  dependencies=$(jq -er --arg crate "$crate" '
    [.packages[] | select(.name == $crate)]
    | if length == 1 then .[0] else error("crate not found: " + $crate) end
    | [.dependencies[] | select(.kind != "dev") | .name] | join(" ")
  ' <<<"$metadata")
  for dependency in $dependencies; do
    if [[ " $allowed " != *" $dependency "* ]]; then
      echo "error: $crate must not depend on $dependency" >&2
      status=1
    fi
  done
done

if [[ $status -eq 0 ]]; then
  echo "Dependency rules hold for ${#rules[@]} crates."
fi
exit "$status"
