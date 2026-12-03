#!/bin/sh
# size_check.sh FILE MAX_BYTES: exit 0 if FILE is at most MAX_BYTES bytes,
# 1 if it is over, 2 on a usage error. scripts/release.sh calls it with a
# fixed limit; the argument exists so the check can be tested on a small
# file.
set -eu
[ $# -eq 2 ] || { echo "usage: size_check.sh FILE MAX_BYTES" >&2; exit 2; }
FILE=$1; MAX=$2
case "$MAX" in ''|*[!0-9]*) echo "FAIL(size): limit '$MAX' is not a byte count" >&2; exit 2 ;; esac
[ -f "$FILE" ] || { echo "FAIL(size): no file at $FILE" >&2; exit 2; }
SIZE=$(wc -c < "$FILE" | tr -d ' ')
if [ "$SIZE" -gt "$MAX" ]; then
    echo "FAIL(size): $FILE is $SIZE bytes, $((SIZE - MAX)) over the limit of $MAX bytes"
    exit 1
fi
echo "OK(size): $FILE is $SIZE bytes, $((MAX - SIZE)) under the limit of $MAX bytes"
