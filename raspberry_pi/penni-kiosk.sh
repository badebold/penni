#!/bin/sh
# Launch the penni kiosk: wait for the local server, then open Chromium
# fullscreen. Started from the labwc desktop session via penni-kiosk.desktop.
set -eu

BASE="http://127.0.0.1:3000"

# The server is a separate systemd service; wait for it to answer before
# launching the browser so we don't flash an error page on boot.
until curl -sf "$BASE/healthz" >/dev/null 2>&1; do
    sleep 1
done

# On a restart (systemd Restart=always, or a manual restart) a previous
# Chromium may have left a stale profile lock that blocks the new instance.
# Clear it so the kiosk always comes back up.
rm -f "$HOME/.config/chromium/Singleton"* 2>/dev/null || true

# --ozone-platform=wayland: render natively on the labwc Wayland session. This
#   is the real fix for the blank white page — the default XWayland path breaks
#   on the Pi. With native Wayland the GPU works, so we keep hardware rendering.
# --ignore-gpu-blocklist: Chromium blocklists the Pi's V3D GPU by default;
#   this enables hardware acceleration (uses the /dev/dri/renderD128 v3d node).
# --password-store=basic: skip the GNOME keyring password prompt on first run.
# The rest suppress first-run/restore/update prompts on a headless appliance.
exec chromium \
    --kiosk \
    --ozone-platform=wayland \
    --ignore-gpu-blocklist \
    --enable-gpu-rasterization \
    --password-store=basic \
    --autoplay-policy=no-user-gesture-required \
    --noerrdialogs \
    --disable-infobars \
    --disable-session-crashed-bubble \
    --disable-features=TranslateUI \
    --check-for-update-interval=31536000 \
    --overscroll-history-navigation=0 \
    "$BASE/?kiosk"
