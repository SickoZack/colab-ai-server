#!/bin/sh
# The compiler, for the packages (build-all.sh): the folders of this computer, the one of the project wherever it is, and the
# name of who builds in them, do not end up inside the programs.
exec "$@" --remap-path-prefix="${CARGO_HOME:-$HOME/.cargo}=/cargo" --remap-path-prefix="$HOME=/home" \
  --remap-path-prefix="$(dirname "$(readlink -f "$0")")=/app"
