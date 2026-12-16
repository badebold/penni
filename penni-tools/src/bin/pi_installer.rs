use eyre::{OptionExt, Result, WrapErr, bail};
use std::path::{Path, PathBuf};
use xshell::{Shell, cmd};

#[derive(Debug, Clone, Copy)]
struct Opts {
    dry_run: bool,
}

fn usage() -> &'static str {
    "pi_installer - Raspberry Pi provisioning for this repo

USAGE:
  pi_installer [OPTIONS]

OPTIONS:
  -n, --dry-run     Print commands and file operations without executing them
  -h, --help        Show this help

NOTES:
  - Run this from the repo root (must contain ./raspberry_pi)
  - Privileged operations are executed via sudo
"
}

fn parse_args() -> Result<Opts> {
    let mut dry_run = false;

    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "-n" | "--dry-run" => dry_run = true,
            "-h" | "--help" => {
                eprintln!("{}", usage());
                std::process::exit(0);
            }
            other => bail!("unknown argument: {other}\n\n{}", usage()),
        }
    }

    Ok(Opts { dry_run })
}

fn main() -> Result<()> {
    let opts = parse_args()?;
    let sh = Shell::new()?;

    let repo_root = sh.current_dir();
    let rp_dir = repo_root.join("raspberry_pi");
    if !rp_dir.exists() {
        bail!(
            "expected to find {}/raspberry_pi (run from repo root)",
            repo_root.display()
        );
    }

    if opts.dry_run {
        eprintln!("[dry-run] enabled: commands will be printed but not executed");
    }

    // --- Install deps ---
    //
    // - pipewire / pipewire-pulse / wireplumber: audio server + session manager
    // - libspa-0.2-bluetooth: the bluez SPA plugin; without it PipeWire cannot
    //   do ANY Bluetooth audio (no A2DP sink), so the bluez5.* config below is inert
    // - bluez: the Bluetooth daemon
    // - bluez-tools: provides /usr/bin/bt-agent used by bt-agent.service
    // - chromium: renders the penni ui in kiosk mode (the ui is a web app)
    // - curl: used by the kiosk script to wait for the server
    // - wtype: sends the labwc keybind that hides the startup cursor
    run(&sh, opts, "sudo apt update")?;
    run(
        &sh,
        opts,
        "sudo apt install -y pipewire pipewire-pulse wireplumber libspa-0.2-bluetooth \
         bluez bluez-tools chromium curl wtype",
    )?;

    // --- Bluetooth settings ---
    sudo_cp(
        &sh,
        opts,
        rp_dir.join("bluetooth.conf"),
        "/etc/bluetooth/main.conf",
    )?;
    sudo_cp(
        &sh,
        opts,
        rp_dir.join("bt-agent.service"),
        "/etc/systemd/system/bt-agent.service",
    )?;

    // Auto-trust devices as they pair. bt-agent authenticates pairing but never
    // marks devices trusted, so without this a paired phone/computer stays
    // "Trusted: no" and bluez can refuse its later connection/auto-reconnect.
    run(
        &sh,
        opts,
        &format!(
            "sudo install -m 0755 {} /usr/local/bin/bt-autotrust",
            rp_dir.join("bt-autotrust.sh").display()
        ),
    )?;
    sudo_cp(
        &sh,
        opts,
        rp_dir.join("bt-autotrust.service"),
        "/etc/systemd/system/bt-autotrust.service",
    )?;

    // Set name using alias (systemd drop-in)
    run(
        &sh,
        opts,
        "sudo mkdir -p /etc/systemd/system/bluetooth.service.d",
    )?;
    sudo_cp(
        &sh,
        opts,
        rp_dir.join("alias.conf"),
        "/etc/systemd/system/bluetooth.service.d/alias.conf",
    )?;

    run(&sh, opts, "sudo systemctl daemon-reload")?;
    // Restart bluetooth so the new /etc/bluetooth/main.conf and the alias.conf
    // drop-in (ExecStartPost) take effect now instead of only after a reboot.
    run(&sh, opts, "sudo systemctl restart bluetooth.service")?;
    // enable --now: start the pairing agent immediately as well as at boot.
    run(&sh, opts, "sudo systemctl enable --now bt-agent.service")?;
    run(&sh, opts, "sudo systemctl enable --now bt-autotrust.service")?;

    // --- Install boot config ---
    sudo_cp(
        &sh,
        opts,
        rp_dir.join("config.txt"),
        "/boot/firmware/config.txt",
    )?;

    // --- Pipewire config ---
    let home = dirs::home_dir().ok_or_eyre("failed to resolve home directory")?;
    // The account the kiosk/server run under. Falls back to the home dir name.
    let user = std::env::var("USER")
        .ok()
        .filter(|u| !u.is_empty())
        .or_else(|| {
            home.file_name()
                .and_then(|n| n.to_str())
                .map(ToString::to_string)
        })
        .ok_or_eyre("failed to determine the current user")?;

    // Let the kiosk user set the official DSI panel backlight through sysfs.
    // The device name differs by Pi model, so the udev rule matches its
    // common I2C address rather than a fixed bus number.
    sudo_cp(
        &sh,
        opts,
        rp_dir.join("penni-backlight.rules"),
        "/etc/udev/rules.d/99-penni-backlight.rules",
    )?;
    run(&sh, opts, &format!("sudo usermod -a -G video {user}"))?;
    run(
        &sh,
        opts,
        "sudo udevadm control --reload-rules && sudo udevadm trigger --subsystem-match=backlight",
    )?;

    let wp_dir = home.join(".config/wireplumber/wireplumber.conf.d");
    mkdir_p(opts, &wp_dir)?;
    copy_user(
        opts,
        rp_dir.join("50-penni.conf"),
        wp_dir.join("50-penni.conf"),
    )?;

    // --- Rust toolchain ---
    //
    // The Rust toolchain is installed by the bootstrap script (raspberry_pi/
    // install.sh) before this tool can run — you need cargo to invoke
    // `cargo pi_installer` in the first place. Here we just locate it.
    let cargo_bin = home.join(".cargo/bin");
    let rustup = cargo_bin.join("rustup");
    let cargo = cargo_bin.join("cargo");

    if !opts.dry_run {
        if !rustup.exists() || !cargo.exists() {
            bail!(
                "rustup/cargo not found under {} — run raspberry_pi/install.sh first",
                cargo_bin.display()
            );
        }
    } else {
        eprintln!(
            "[dry-run] would require rustup at {} and cargo at {}",
            rustup.display(),
            cargo.display()
        );
    }

    // The client is compiled to wasm by server/build.rs via wasm-pack.
    run(&sh, opts, &format!("\"{}\" target add wasm32-unknown-unknown", rustup.display()))?;
    run(&sh, opts, &format!("\"{}\" install wasm-pack", cargo.display()))?;

    // Build + install the credential tool as `penni-config`, so it can be re-run
    // on the Pi later (over SSH) without the repo/cargo. Same binary as
    // `cargo setup`.
    run(
        &sh,
        opts,
        &format!("\"{}\" build --release -p penni-tools --bin setup", cargo.display()),
    )?;
    run(
        &sh,
        opts,
        &format!(
            "sudo install -m 0755 {} /usr/local/bin/penni-config",
            repo_root.join("target/release/setup").display()
        ),
    )?;
    // Prompt for Subsonic credentials only on first install; on re-runs the
    // existing config is kept (change it later with `penni-config`). This also
    // keeps the installer non-interactive when credentials are already set.
    let config_toml = home.join(".config/penni/config.toml");
    if config_toml.exists() {
        eprintln!(
            "config.toml already present at {} — skipping credential prompt (run `penni-config` to change).",
            config_toml.display()
        );
    } else {
        run(&sh, opts, "/usr/local/bin/penni-config")?;
    }

    // Build the server only. The ui is a web app served by penni-server (which
    // embeds the wasm client), so we don't build the tauri desktop app on the Pi
    // — a huge saving, since that would pull in the whole gtk/webkit stack.
    // Instead the server runs as a daemon and Chromium renders the ui in kiosk mode.
    run(
        &sh,
        opts,
        &format!("\"{}\" build --release -p penni-server", cargo.display()),
    )?;
    let server_bin = repo_root.join("target/release/penni-server");
    run(
        &sh,
        opts,
        &format!("sudo install -m 0755 {} /usr/local/bin/penni-server", server_bin.display()),
    )?;

    // Server runs as a systemd service, bound to 0.0.0.0 so it's reachable from
    // other devices on the LAN (shared session). Starts at boot before the desktop.
    // The unit is a template; fill in the invoking user/home so it works for any
    // account, not just "penni".
    install_service(
        &sh,
        opts,
        &rp_dir.join("penni-server.service"),
        &user,
        &home,
    )?;
    run(&sh, opts, "sudo systemctl daemon-reload")?;
    run(&sh, opts, "sudo systemctl enable --now penni-server.service")?;

    // Kiosk launcher: waits for the server, then opens Chromium fullscreen.
    run(
        &sh,
        opts,
        &format!(
            "sudo install -m 0755 {} /usr/local/bin/penni-kiosk",
            rp_dir.join("penni-kiosk.sh").display()
        ),
    )?;

    // Kiosk as a systemd *user* service: auto-restarts on crash and is
    // controllable with `systemctl --user restart penni-kiosk`.
    let user_units = home.join(".config/systemd/user");
    mkdir_p(opts, &user_units)?;
    copy_user(
        opts,
        rp_dir.join("penni-kiosk.service"),
        user_units.join("penni-kiosk.service"),
    )?;
    // Reload the user manager so the new/changed unit is picked up (best-effort:
    // during provisioning the user bus may not be up yet — autostart starts it).
    run(
        &sh,
        opts,
        "systemctl --user daemon-reload 2>/dev/null || true",
    )?;

    // Launch the kiosk service from a minimal labwc autostart. This replaces the
    // default Raspberry Pi OS autostart (panel + file manager), so the desktop
    // panel — and its notification popups, e.g. "Bluetooth connected" — never
    // appear over the kiosk.
    let labwc_dir = home.join(".config/labwc");
    mkdir_p(opts, &labwc_dir)?;
    copy_user(
        opts,
        rp_dir.join("labwc-autostart"),
        labwc_dir.join("autostart"),
    )?;

    let rc_xml = labwc_dir.join("rc.xml");
    run(
        &sh,
        opts,
        &format!(
            "if pgrep -x labwc >/dev/null 2>&1; then /usr/bin/autotouch; fi; \
             if [ -f {rc} ]; then \
               sed -i 's/mouseEmulation=\"yes\"/mouseEmulation=\"no\"/g' {rc}; \
             else \
               printf '%s\\n' '<?xml version=\"1.0\"?>' '<openbox_config xmlns=\"http://openbox.org/3.4/rc\">' '  <touch mouseEmulation=\"no\"/>' '</openbox_config>' > {rc}; \
             fi; \
             if ! grep -q '<hideCursor>' {rc}; then \
               sed -i 's#</openbox_config>#  <mouse><hideCursor>yes</hideCursor><hideCursorDelay>0</hideCursorDelay></mouse></openbox_config>#' {rc}; \
             fi; \
             if ! grep -q 'name=\"HideCursor\"' {rc}; then \
               sed -i 's#</openbox_config>#  <keyboard><keybind key=\"A-W-h\"><action name=\"HideCursor\"/><action name=\"WarpCursor\" x=\"-1\" y=\"-1\"/></keybind></keyboard></openbox_config>#' {rc}; \
             fi; \
             if pgrep -x labwc >/dev/null 2>&1; then LABWC_PID=$(pgrep -x labwc) labwc --reconfigure || true; fi",
            rc = rc_xml.display(),
        ),
    )?;

    eprintln!("Done. The penni server is running now (http://<pi-ip>:3000).");
    eprintln!("Reboot to apply the boot/Bluetooth config and launch the kiosk: sudo reboot");
    Ok(())
}

fn run(sh: &Shell, opts: Opts, command_line: &str) -> Result<()> {
    if opts.dry_run {
        eprintln!("[dry-run] {command_line}");
        return Ok(());
    }

    // Use a shell so we can keep the command strings compact and close to the original script.
    // Note: this assumes a POSIX shell is available on the target system (true for Debian/RPi).
    cmd!(sh, "sh -c {command_line}")
        .run()
        .with_context(|| format!("command failed: {command_line}"))?;
    Ok(())
}

/// Render the systemd unit template (substituting the user/home) and install it.
fn install_service(sh: &Shell, opts: Opts, template: &Path, user: &str, home: &Path) -> Result<()> {
    let dst = "/etc/systemd/system/penni-server.service";
    if opts.dry_run {
        eprintln!(
            "[dry-run] render {} (user={user}, home={}) -> sudo install {dst}",
            template.display(),
            home.display()
        );
        return Ok(());
    }

    let rendered = std::fs::read_to_string(template)
        .with_context(|| format!("read {}", template.display()))?
        .replace("__USER__", user)
        .replace("__HOME__", &home.to_string_lossy());

    let tmp = std::env::temp_dir().join("penni-server.service");
    std::fs::write(&tmp, rendered).with_context(|| format!("write {}", tmp.display()))?;
    cmd!(sh, "sudo install -m 0644 {tmp} {dst}")
        .run()
        .with_context(|| format!("install {dst}"))?;
    Ok(())
}

fn sudo_cp(sh: &Shell, opts: Opts, src: PathBuf, dst: impl AsRef<Path>) -> Result<()> {
    let dst = dst.as_ref();

    if opts.dry_run {
        eprintln!("[dry-run] sudo cp {} {}", src.display(), dst.display());
        return Ok(());
    }

    cmd!(sh, "sudo cp {src} {dst}")
        .run()
        .with_context(|| format!("sudo cp {} {}", src.display(), dst.display()))?;
    Ok(())
}

fn mkdir_p(opts: Opts, path: &Path) -> Result<()> {
    if opts.dry_run {
        eprintln!("[dry-run] mkdir -p {}", path.display());
        return Ok(());
    }
    std::fs::create_dir_all(path).with_context(|| format!("mkdir -p {}", path.display()))?;
    Ok(())
}

fn copy_user(opts: Opts, src: PathBuf, dst: PathBuf) -> Result<()> {
    if opts.dry_run {
        eprintln!("[dry-run] cp {} {}", src.display(), dst.display());
        return Ok(());
    }
    std::fs::copy(&src, &dst)
        .with_context(|| format!("cp {} {}", src.display(), dst.display()))?;
    Ok(())
}
