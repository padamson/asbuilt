#!/usr/bin/env bash
#
# Whether the action's `command:` input, run by asbuilt <version>, lays
# views out with a system Graphviz `dot`: prints `render` or `docs`, or
# nothing.
#
#   action/needs-graphviz.sh "docs -o site" 0.4.0     # docs
#   action/needs-graphviz.sh "docs -o site" 0.5.0     # (nothing)
#
# From 0.5.0, asbuilt lays views out with the WebAssembly Graphviz LikeC4
# ships and runs no `dot`. A release before that still does, and the
# action's ref moves apart from the pin in asbuilt.toml (Dependabot bumps
# the one and not the other), so the install stays for those releases. A
# version that does not read as 0.5.0 or later gets the install too.
#
# The subcommand is the first word that is neither an option nor the value
# of --config, so an argument spelled `docs` (`-o docs`) is not one;
# `docs --no-render` reuses rendered views and needs no Graphviz. No glob
# expansion: the words are read as the action passes them to asbuilt.
set -euf -o pipefail

IFS=. read -r major minor _ <<< "${2:-}"
minor=${minor%%-*}
if [[ "$major" =~ ^[0-9]+$ && "$minor" =~ ^[0-9]+$ ]] &&
  { [ "$major" -gt 0 ] || [ "$minor" -ge 5 ]; }; then
  exit 0
fi

subcommand="" no_render="" skip=""
for word in $1; do
  if [ -n "$skip" ]; then
    skip=""
    continue
  fi
  case "$word" in
    --config) skip=1 ;;
    --no-render) no_render=1 ;;
    -*) ;;
    *) [ -n "$subcommand" ] || subcommand="$word" ;;
  esac
done

case "$subcommand" in
  render) echo render ;;
  docs) [ -n "$no_render" ] || echo docs ;;
esac
