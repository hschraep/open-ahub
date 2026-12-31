#!/bin/sh
# open-ahub: make udev forget the rule once the package is gone.
# dpkg calls this with $1 = remove | purge | disappear | abort-* — the rule
# file is already deleted when remove/purge/disappear run.
case "$1" in
  remove|purge|disappear)
    if command -v udevadm >/dev/null 2>&1; then
      udevadm control --reload-rules || true
      udevadm trigger --subsystem-match=hidraw || true
    fi
    ;;
esac
exit 0