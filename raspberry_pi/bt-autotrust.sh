#!/bin/sh
# Trust every Bluetooth device as soon as it pairs.
#
# bt-agent (NoInputNoOutput) authenticates pairing but never marks devices
# trusted, so a freshly paired phone/computer stays "Trusted: no" and bluez can
# refuse its later connection/auto-reconnect. This watches for pairings and
# trusts them, so any device that pairs once can always reconnect.
set -eu

trust_untrusted() {
    # Trust any paired-but-untrusted device.
    bluetoothctl devices Paired 2>/dev/null | while read -r _ mac _; do
        case "$(bluetoothctl info "$mac" 2>/dev/null)" in
            *"Trusted: no"*) bluetoothctl trust "$mac" >/dev/null 2>&1 || true ;;
        esac
    done
}

# Catch up on anything already paired, then react to pairing events.
trust_untrusted

dbus-monitor --system \
    "type='signal',sender='org.bluez',interface='org.freedesktop.DBus.Properties',member='PropertiesChanged'" \
    2>/dev/null | while read -r line; do
    case "$line" in
        *Paired*|*Device1*) trust_untrusted ;;
    esac
done
