#!/bin/sh
# open-ahub: activate the udev rule after install/upgrade.
# dpkg calls this with $1 = configure | abort-upgrade | abort-remove | abort-deconfigure.
case "$1" in
  configure)
    if command -v udevadm >/dev/null 2>&1; then
      # Reload the rules and re-apply them to already-connected devices so the
      # mouse works without a replug. Never fail the installation when udevd
      # is not running (containers/chroots).
      udevadm control --reload-rules || true
      udevadm trigger --subsystem-match=hidraw || true
    fi
    ;;
esac
exit 0