#!/bin/bash
DIR="$( cd "$( dirname "${BASH_SOURCE[0]}" )" && pwd )"
BIN="$DIR/target/release/ebar"

# CLI commands are forwarded without restarting the bar.
if [ $# -gt 0 ]; then
    "$BIN" "$@"
    exit 0
fi

if ! cargo build --release --manifest-path "$DIR/Cargo.toml"; then
    notify-send "ebar (Rust) compilation failed"
    exit 1
fi

killall ebar 2>/dev/null
"$BIN" &
