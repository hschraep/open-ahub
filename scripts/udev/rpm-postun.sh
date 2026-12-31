#!/bin/sh
# open-ahub: make udev forget the rule once the package is fully removed.
# RPM calls %postun with $1 = number of versions remaining (0 = removed; >0 =
# upgrade — the incoming version's %post reloads the rules itself).
if [ "$1" = "0" ] && command -v udevadm >/dev/null 2>&1; then
  udevadm control --reload-rules || true
  udevadm trigger --subsystem-match=hidraw || true
fi
exit 0