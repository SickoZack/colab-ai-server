#!/bin/sh
# The compiler, for the packages (build-all.sh): the folders of this computer, and the name of who builds in them, do
# not end up inside the programs.
exec "$@" --remap-path-prefix="${CARGO_HOME:-$HOME/.cargo}=/cargo" --remap-path-prefix="$HOME=/home"
