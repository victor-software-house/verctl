#!/usr/bin/env bash
if [ "$1" = metadata ]; then exec "__REAL__" "$@"; fi
echo "$*" >> "__TOOLS__/cargo.log"
if [ "$1" = package ]; then
    shift
    args=(package --no-verify --allow-dirty)
    for arg in "$@"; do
        [ "$arg" = "--locked" ] || args+=("$arg")
    done
    exec "__REAL__" "${args[@]}"
fi
crate=
prev=
for arg in "$@"; do
    case "$prev" in
        --manifest-path) crate=$(basename "$(dirname "$arg")") ;;
        --package) crate=$arg ;;
    esac
    prev=$arg
done
echo "$crate $CARGO_REGISTRY_TOKEN" >> "__TOOLS__/tokens.log"
touch "__TOOLS__/$crate.up"
