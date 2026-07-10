#!/usr/bin/env bash
# Bootstrap penni on a clean Raspberry Pi OS (Desktop, labwc session).
#
# This is the entry point for a fresh Pi: it installs the Rust toolchain (which
# you need before `cargo pi_installer` can run), then hands off to the installer,
# which provisions PipeWire/Bluetooth, builds the server, and sets up the kiosk.
#
# Usage (from a clone of this repo):
#   ./raspberry_pi/install.sh            # provision
#   ./raspberry_pi/install.sh --dry-run  # preview
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$REPO_ROOT"

# Prerequisites: a C linker for the Rust toolchain, plus curl to fetch rustup.
sudo apt-get update
sudo apt-get install -y curl build-essential

# Install Rust if it isn't already available.
if ! [ -x "$HOME/.cargo/bin/cargo" ]; then
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
fi
# shellcheck disable=SC1091
. "$HOME/.cargo/env"

# Provision the Pi (installs packages/configs, builds + installs penni).
exec cargo pi_installer "$@"
