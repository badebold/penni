# Building the penni Android app

penni on Android is a **standalone player**: the app embeds the same in-process
`penni-server` used on desktop and plays audio in the system WebView. The settings
menu discovers `_penni._tcp.local.` sessions through Android network-service
discovery and can explicitly join one as a remote controller.

This targets a **physical phone over USB**, which keeps the toolchain small — no
emulator system images and no Android Studio.

## Toolchain (minimal footprint)

The NDK (~1–1.5 GB) is the only large item. Everything else is small.

1. Rust target (one is enough for modern phones):

   ```sh
   rustup target add aarch64-linux-android
   ```

2. CLI tools (already required by the repo):

   ```sh
   cargo install tauri-cli wasm-pack
   ```

3. JDK — must be **17 to 21**. Newer JDKs (24/25/26) break the Gradle/AGP
   Kotlin toolchain with `A problem occurred configuring project ':buildSrc' >
   <version>`. Check with `java -version`; if it's outside 17–21, install a
   compatible one and point `JAVA_HOME` at it:

   ```sh
   brew install openjdk@21
   ```

4. Android SDK command-line tools (no Android Studio):

   ```sh
   brew install --cask android-commandlinetools
   ```

5. Install only the needed SDK packages:

   ```sh
   sdkmanager "platform-tools" "platforms;android-34" "build-tools;34.0.0" "ndk;27.2.12479018"
   ```

6. `cmake` for the rustls crypto backend (`aws-lc-sys`):

   ```sh
   brew install cmake
   ```

7. Environment (add to your shell profile):

   ```sh
   export JAVA_HOME="/opt/homebrew/opt/openjdk@21/libexec/openjdk.jdk/Contents/Home"
   export ANDROID_HOME="$HOME/Library/Android/sdk"
   export NDK_HOME="$ANDROID_HOME/ndk/29.0.13846066"
   export PATH="$JAVA_HOME/bin:$ANDROID_HOME/platform-tools:$PATH"
   ```

Do not use Docker for this — a Docker image duplicates the SDK/NDK and costs more
disk, the opposite of the goal.

## Build (one-liner)

Once the toolchain above is installed:

```sh
cargo apk               # signed release APK -> penni-release.apk
cargo apk -- --install  # also adb-installs it to a connected device
```

(The `--` is required: it passes `--install` to the tool rather than to cargo.)

`cargo apk` auto-detects JAVA_HOME (17–21) / ANDROID_HOME / NDK, rebuilds the web
client on the host, runs `tauri android init` on first use, enables loopback
cleartext for the release build, builds the release APK, and signs it with a
keystore it generates at `~/.config/penni/android-release.jks` (reused so app
updates stay installable). Output: `penni-release.apk` at the repo root.

The manual steps below are the same thing broken out, for reference or debugging.

## Build (manual)

1. Build once on the host so the WASM client (`penni-client/dist`) is populated.
   The Android build reuses it; skip this and the cross-compile has nothing to
   embed:

   ```sh
   cargo build -p penni-app
   ```

   After changing client Rust code, rebuild the client on the **host** with
   `cargo build -p penni-server` before packaging Android. This host build
   refreshes the embedded client automatically. Do not build a stale client
   bundle from the Android cross-compilation environment.
   The Android build then embeds the already-built `penni-client/dist/pkg`.

2. Generate the Android project (once):

   ```sh
   cargo tauri android init
   ```

3. Apply the cleartext-to-loopback config (required — Android blocks cleartext
   HTTP by default, and the WebView loads `http://127.0.0.1:3000`). After `init`:

   - Copy `penni-app/android/network_security_config.xml` to
     `penni-app/gen/android/app/src/main/res/xml/network_security_config.xml`.
   - In `penni-app/gen/android/app/src/main/AndroidManifest.xml`, add to the
     `<application>` element:

     ```xml
     android:networkSecurityConfig="@xml/network_security_config"
     ```

   `penni-app/gen/` is gitignored, so the tracked source of truth is
   `penni-app/android/network_security_config.xml`. Re-running `cargo tauri
   android init` regenerates the manifest — re-apply both edits after any re-init.

4. Generate launcher icons (writes into the generated project). The Android
   adaptive icon uses a standalone play triangle foreground, a charcoal
   background, and a monochrome triangle for themed icons. Its source artwork
   is in `penni-app/android/icons/android-*.svg`:

   ```sh
   cargo tauri icon penni-app/android/icons/android-adaptive.json
   ```

5. Build the APK.

   For testing, build the **debug** variant — it is signed with the debug
   keystore automatically, so it installs directly:

   ```sh
   cargo tauri android build --apk --debug --target aarch64
   adb install -r penni-app/gen/android/app/build/outputs/apk/universal/debug/app-universal-debug.apk
   ```

   The **release** variant is produced **unsigned**
   (`.../apk/universal/release/app-universal-release-unsigned.apk`) and will be
   rejected by `adb install` until signed. To sign it, create a keystore once and
   run `apksigner`:

   ```sh
   keytool -genkey -v -keystore ~/penni-release.jks -keyalg RSA -keysize 2048 \
     -validity 10000 -alias penni
   "$ANDROID_HOME"/build-tools/34.0.0/apksigner sign \
     --ks ~/penni-release.jks --out penni-release.apk \
     penni-app/gen/android/app/build/outputs/apk/universal/release/app-universal-release-unsigned.apk
   adb install -r penni-release.apk
   ```

Enable USB debugging on the phone and connect it before `adb install`.

## First launch: entering credentials

There is no `cargo setup` wizard on a phone. On first launch the app has no
Subsonic config, so it shows a **setup** screen asking for server URL, username,
and password. Saving writes the config into the app's storage and loads your
playlists. To change credentials later, the same screen appears whenever no valid
config is found.

## Debugging

- Logs: `adb logcat | grep -i penni` (or the `RustStdoutStderr` tag). The
  embedded server logs `listening` on start. `EADDRINUSE` means it tried to bind
  twice — report it; the app guards against this.
- WebView console/network: open `chrome://inspect` in desktop Chrome with the
  device connected. A blank page usually means cleartext was blocked (step 3) —
  look for `net::ERR_CLEARTEXT_NOT_PERMITTED`.
- Fast iteration: `cargo tauri android dev` against the connected device.

## Background playback

Playback keeps going with the screen off, with lock-screen play/pause/next/prev
controls. This is implemented by the `tauri-plugin-penni-media` crate, a local
Tauri v2 Android plugin (`tauri-plugin-penni-media/android`) that runs a
foreground service holding a `MediaSession`; `penni-client/dist/index.html`
polls the app's *rendered* player state (`#play_btn`'s active class,
`#progress`, track text — not `#player` directly, since a share-session
controller device never actually plays local audio) into it, and routes its
control events back as synthetic `mousedown`s on the existing player buttons
(what they actually listen for) — no change to the `/ws` command path.

While playback is active, the service also holds a partial CPU wake lock. The
foreground service protects the process from ordinary background limits, while
the wake lock keeps the WebView's Web Audio worklet running when the screen is
off. It is released when playback pauses or the service is destroyed.

On first playback the OS prompts for the notification permission
(`POST_NOTIFICATIONS`, Android 13+) — accept it, or the media notification (and
therefore the foreground service keeping playback alive) won't appear.

The plugin's Gradle wiring (`tauri.settings.gradle`) is regenerated by
`penni-app`'s build script on every build (Cargo's `links` metadata mechanism),
so no re-init is needed when pulling in plugin changes. `tauri android init`
does, however, reset the launcher icons to Tauri's placeholder — `cargo apk`
re-runs `cargo tauri icon` with `penni-app/android/icons/android-adaptive.json` on every
invocation to guard against this; if
you're building by hand, re-run step 4 after any `tauri android init`.

## Known limitations

- **Battery/lifecycle**: Android may still kill the process under memory
  pressure; the foreground service (`START_STICKY`) gets it restarted, but a
  killed-then-restarted session loses in-memory playback state until the client
  reconnects over `/ws`.
