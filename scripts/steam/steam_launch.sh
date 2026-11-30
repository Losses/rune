#!/bin/sh
set -eu

DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
export PATH="$DIR:$PATH"
export LD_LIBRARY_PATH="$DIR/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
if [ -d "$DIR/share" ]; then
  export XDG_DATA_DIRS="$DIR/share:${XDG_DATA_DIRS:-/usr/local/share:/usr/share}"
fi

# Steam injects LC_ALL=C into Linux child environments, overriding LANG and
# causing GLib/Flutter to fall back from the user's system locale. Drop a
# forced C/POSIX LC_ALL when a real locale variable is available.
case "${LC_ALL:-}" in
  C|C.*|POSIX)
    if [ -n "${LANG:-}" ] || [ -n "${LC_MESSAGES:-}" ] || [ -n "${LANGUAGE:-}" ]; then
      unset LC_ALL
    fi
    ;;
esac

chmod +x "$DIR/rune" 2>/dev/null || true

exec "$DIR/rune" "$@"
