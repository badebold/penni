use std::path::{Path, PathBuf};
use std::process::Command;

use eyre::{Result, WrapErr, bail, eyre};
use xshell::{Shell, cmd};

const KEYSTORE_PASS: &str = "penni-release";
const KEY_ALIAS: &str = "penni";

fn main() {
    if let Err(e) = run() {
        eprintln!("penni apk: {e:?}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let sh = Shell::new()?;
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .ok_or_else(|| eyre!("cannot locate repo root"))?
        .to_path_buf();
    sh.change_dir(&root);

    let java_home = find_jdk()?;
    let android_home = find_android_sdk()?;
    let ndk_home = find_ndk(&android_home)?;
    let build_tools = newest_versioned_dir(&android_home.join("build-tools"))
        .wrap_err("no Android build-tools installed (sdkmanager \"build-tools;34.0.0\")")?;

    eprintln!("[penni apk] JAVA_HOME  {}", java_home.display());
    eprintln!("[penni apk] ANDROID    {}", android_home.display());
    eprintln!("[penni apk] NDK        {}", ndk_home.display());

    sh.set_var("JAVA_HOME", &java_home);
    sh.set_var("ANDROID_HOME", &android_home);
    sh.set_var("NDK_HOME", &ndk_home);

    if !root.join("penni-app/gen/android").exists() {
        eprintln!("[penni apk] no android project yet; running tauri android init…");
        cmd!(sh, "cargo tauri android init").run()?;
    }
    ensure_release_cleartext(&root)?;

    let keystore = ensure_keystore(&sh, &java_home)?;

    eprintln!("[penni apk] building web client on host…");
    cmd!(sh, "cargo build -p penni-server")
        .env("PENNI_BUILD_CLIENT", "1")
        .run()?;

    cmd!(sh, "touch penni-server/build.rs").run()?;

    eprintln!("[penni apk] building release apk…");
    cmd!(sh, "cargo tauri android build --apk --target aarch64").run()?;

    let unsigned = root.join(
        "penni-app/gen/android/app/build/outputs/apk/universal/release/app-universal-release-unsigned.apk",
    );
    if !unsigned.exists() {
        bail!("unsigned apk not found at {}", unsigned.display());
    }

    let aligned = root.join("target/penni-release-aligned.apk");
    let signed = root.join("penni-release.apk");
    let zipalign = build_tools.join("zipalign");
    let apksigner = build_tools.join("apksigner");

    eprintln!("[penni apk] signing…");
    cmd!(sh, "{zipalign} -f -p 4 {unsigned} {aligned}").run()?;
    cmd!(
        sh,
        "{apksigner} sign --ks {keystore} --ks-pass pass:{KEYSTORE_PASS} --ks-key-alias {KEY_ALIAS} --key-pass pass:{KEYSTORE_PASS} --out {signed} {aligned}"
    )
    .run()?;
    let _ = std::fs::remove_file(&aligned);

    eprintln!();
    eprintln!("[penni apk] signed release APK: {}", signed.display());
    if std::env::args().any(|a| a == "--install" || a == "-i") {
        eprintln!("[penni apk] installing to device…");
        let adb = android_home.join("platform-tools").join("adb");
        cmd!(sh, "{adb} install -r {signed}").run()?;
    } else {
        eprintln!("[penni apk] install with: adb install -r {}", signed.display());
    }
    Ok(())
}

fn ensure_release_cleartext(root: &Path) -> Result<()> {
    let gradle = root.join("penni-app/gen/android/app/build.gradle.kts");
    if !gradle.exists() {
        return Ok(());
    }
    let contents = std::fs::read_to_string(&gradle)?;
    let patched = contents.replace(
        "manifestPlaceholders[\"usesCleartextTraffic\"] = \"false\"",
        "manifestPlaceholders[\"usesCleartextTraffic\"] = \"true\"",
    );
    if patched != contents {
        eprintln!("[penni apk] enabling loopback cleartext for the release build");
        std::fs::write(&gradle, patched)?;
    }
    Ok(())
}

fn ensure_keystore(sh: &Shell, java_home: &Path) -> Result<PathBuf> {
    let dir = dirs::config_dir()
        .ok_or_else(|| eyre!("cannot determine config dir"))?
        .join("penni");
    std::fs::create_dir_all(&dir)?;
    let keystore = dir.join("android-release.jks");
    if !keystore.exists() {
        eprintln!("[penni apk] generating signing keystore at {}", keystore.display());
        let keytool = java_home.join("bin").join("keytool");
        cmd!(
            sh,
            "{keytool} -genkeypair -keystore {keystore} -storepass {KEYSTORE_PASS} -keypass {KEYSTORE_PASS} -alias {KEY_ALIAS} -keyalg RSA -keysize 2048 -validity 10000 -dname CN=penni,O=badebold"
        )
        .run()?;
    }
    Ok(keystore)
}

fn find_jdk() -> Result<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(jh) = std::env::var_os("JAVA_HOME") {
        candidates.push(PathBuf::from(jh));
    }
    for v in ["21", "20", "19", "18", "17"] {
        candidates.push(PathBuf::from(format!(
            "/opt/homebrew/opt/openjdk@{v}/libexec/openjdk.jdk/Contents/Home"
        )));
        candidates.push(PathBuf::from(format!(
            "/usr/local/opt/openjdk@{v}/libexec/openjdk.jdk/Contents/Home"
        )));
    }
    for c in candidates {
        if java_major(&c).is_some_and(|m| (17..=21).contains(&m)) {
            return Ok(c);
        }
    }
    for v in ["21", "20", "17"] {
        if let Ok(out) = Command::new("/usr/libexec/java_home").args(["-v", v]).output() {
            if out.status.success() {
                let p = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
                if p.join("bin").join("java").exists() {
                    return Ok(p);
                }
            }
        }
    }
    bail!("no JDK 17-21 found (Gradle rejects newer). Install one: brew install openjdk@21")
}

fn java_major(home: &Path) -> Option<u32> {
    let java = home.join("bin").join("java");
    if !java.exists() {
        return None;
    }
    let out = Command::new(&java).arg("-version").output().ok()?;
    let text = String::from_utf8_lossy(&out.stderr);
    let start = text.find('"')?;
    let rest = &text[start + 1..];
    let end = rest.find('"')?;
    rest[..end].split('.').next()?.parse().ok()
}

fn find_android_sdk() -> Result<PathBuf> {
    for k in ["ANDROID_HOME", "ANDROID_SDK_ROOT"] {
        if let Some(v) = std::env::var_os(k) {
            let p = PathBuf::from(v);
            if p.exists() {
                return Ok(p);
            }
        }
    }
    let home = dirs::home_dir().ok_or_else(|| eyre!("cannot determine home dir"))?;
    for rel in ["Library/Android/sdk", "Android/Sdk"] {
        let p = home.join(rel);
        if p.exists() {
            return Ok(p);
        }
    }
    bail!("Android SDK not found; set ANDROID_HOME")
}

fn find_ndk(sdk: &Path) -> Result<PathBuf> {
    for k in ["NDK_HOME", "ANDROID_NDK_HOME", "ANDROID_NDK_ROOT"] {
        if let Some(v) = std::env::var_os(k) {
            let p = PathBuf::from(v);
            if p.join("source.properties").exists() {
                return Ok(p);
            }
        }
    }
    newest_versioned_dir(&sdk.join("ndk")).wrap_err("no NDK installed (sdkmanager \"ndk;27.2.12479018\")")
}

fn newest_versioned_dir(parent: &Path) -> Result<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(parent)
        .wrap_err_with(|| format!("cannot read {}", parent.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    dirs.into_iter()
        .next_back()
        .ok_or_else(|| eyre!("nothing under {}", parent.display()))
}
