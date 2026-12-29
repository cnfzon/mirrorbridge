#!/usr/bin/env bash
# Checks the dependency rules of docs/architecture.md for the core crates.
# Development dependencies are ignored, because they are not part of the product.
set -euo pipefail

cd "$(dirname "$0")/.."

# "crate: every runtime or build dependency it may have"
rules=(
  "mirrorbridge-contracts:"
  "mirrorbridge-control: mirrorbridge-contracts async-trait"
  "mirrorbridge-coord: mirrorbridge-contracts"
  "mirrorbridge-orchestrator: mirrorbridge-contracts mirrorbridge-control mirrorbridge-coord"
)

# Platform APIs, async runtimes, network and user interface crates. A core crate
# must not use them, not even through another dependency.
forbidden='^(windows|windows-.*|winapi|winapi-.*|tokio|async-std|smol|reqwest|hyper|wgpu|winit|tauri|egui) '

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
  ' <<<"$metadata" | tr -d '\r')
  # On a line of its own, so that a failure of cargo ends the script.
  tree=$(cargo tree --locked --package "$crate" --edges normal,build --target all --prefix none)
  if indirect=$(grep -E "$forbidden" <<<"$tree"); then
    echo "error: $crate must not reach: $indirect" >&2
    status=1
  fi
  for dependency in $dependencies; do
    if [[ " $allowed " != *" $dependency "* ]]; then
      echo "error: $crate must not depend on $dependency" >&2
      status=1
    fi
  done
done

# Every core crate needs a rule.
for crate in $(jq -r '.packages[]
  | select(.manifest_path | gsub("\\\\"; "/") | contains("/crates/")) | .name' <<<"$metadata" | tr -d '\r'); do
  if [[ " ${rules[*]%%:*} " != *" $crate "* ]]; then
    echo "error: $crate has no dependency rule" >&2
    status=1
  fi
done

if [[ $status -eq 0 ]]; then
  echo "Dependency rules hold for ${#rules[@]} crates."
fi
exit "$status"
