#!/bin/sh
# open-ahub: activate the udev rule after install/upgrade.
# RPM calls %post with $1 = number of installed versions (1 = fresh, >1 = upgrade).
if command -v udevadm >/dev/null 2>&1; then
  udevadm control --reload-rules || true
  udevadm trigger --subsystem-match=hidraw || true
fi
exit 0