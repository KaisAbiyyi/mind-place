//! Windows native messaging registration: configuration, not installed-browser proof.
//! Chrome and Brave discover the same Google Chrome key.
//!
//! [`register`] never redirects an existing registration. [`replace`] does, but
//! only for one state and only with the token of exactly the state the owner
//! confirmed:
//!
//! - the per-user (HKCU) default value is a string naming a manifest on a local
//!   drive that is either missing, or a regular file outside this installation
//!   that declares our own native host name (another Mind Place); and
//! - nothing conflicts in the machine-wide (HKLM) scope.
//!
//! Everything else keeps failing closed: any HKLM conflict, a missing, non-string
//! or empty value, network paths, reparse points, files that are not a Mind Place
//! manifest, and an unexpected file where our own manifest belongs. The other
//! installation's manifest is only read; it is never rewritten or deleted.
//!
//! Errors are `CODE:fixed text`. They never carry a path or a registry value.
use std::{
    fs,
    io::{self, Write},
    path::{Component, Path, PathBuf, Prefix},
    sync::Mutex,
};

use sha2::{Digest, Sha256};
use winreg::{
    enums::{
        HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY,
        KEY_WRITE, REG_CREATED_NEW_KEY, REG_SZ,
    },
    RegKey,
};

use mind_place_archive::NATIVE_HOST_NAME;

static REGISTRATION_GATE: Mutex<()> = Mutex::new(());
const REPARSE_POINT: u32 = 0x400;
const REGISTRY_VIEWS: [u32; 2] = [KEY_WOW64_64KEY, KEY_WOW64_32KEY];
/// A native host manifest is a few hundred bytes.
const MAX_MANIFEST_BYTES: u64 = 64 * 1024;

const UNSUPPORTED: &str = "MP_BROWSER_UNSUPPORTED:Choose Chrome, Edge or Brave";
/// The only state the owner may replace, after confirming it.
const OTHER_INSTALL: &str =
    "MP_BROWSER_OTHER_INSTALL:The browser is connected to another Mind Place installation";
const CHANGED: &str = "MP_BROWSER_CHANGED:The browser connection changed; nothing was replaced";
const MACHINE_CONFLICT: &str =
    "MP_BROWSER_MACHINE_CONFLICT:A machine-wide registration conflicts with this installation";
const UNKNOWN_ENTRY: &str =
    "MP_BROWSER_UNKNOWN_ENTRY:The existing browser registration is not recognized";
const UNEXPECTED_FILE: &str =
    "MP_BROWSER_UNEXPECTED_FILE:An unexpected file is in the place of the native manifest";
const HOST_MISSING: &str = "MP_BROWSER_HOST_MISSING:The native capture host is not installed";
const WRITE_FAILED: &str = "MP_BROWSER_WRITE_FAILED:The browser registration could not be written";

pub fn registry_path(browser: &str) -> Option<String> {
    let prefix = match browser {
        "chrome" | "brave" => r"Software\Google\Chrome",
        "edge" => r"Software\Microsoft\Edge",
        _ => return None,
    };
    Some(format!(r"{prefix}\NativeMessagingHosts\{NATIVE_HOST_NAME}"))
}

struct RegistryRoots<'a> {
    user: &'a RegKey,
    machine: &'a RegKey,
}

/// Another Mind Place installation this user's browser points to.
struct OtherInstall {
    pointer: String,
    /// Digest of the pointer and of the manifest it names. It identifies the
    /// confirmed state without telling the UI the path.
    token: String,
}

enum Found {
    Absent,
    Ours(PathBuf),
    Other(OtherInstall),
}

fn permitted_paths(target: &Path, browser: &str) -> Result<Vec<PathBuf>, String> {
    let parent = target.parent().ok_or(UNEXPECTED_FILE)?;
    let files: &[&str] = match browser {
        "chrome" | "brave" => &["chrome.json", "brave.json"],
        "edge" => &["edge.json"],
        _ => return Err(UNSUPPORTED.into()),
    };
    if !target.is_absolute() || target != parent.join(format!("{browser}.json")) {
        return Err(UNEXPECTED_FILE.into());
    }
    Ok(files.iter().map(|file| parent.join(file)).collect())
}

fn is_regular(path: &Path, file: bool) -> bool {
    use std::os::windows::fs::MetadataExt;
    fs::symlink_metadata(path).is_ok_and(|metadata| {
        metadata.file_attributes() & REPARSE_POINT == 0
            && if file {
                metadata.is_file() && metadata.len() <= MAX_MANIFEST_BYTES
            } else {
                metadata.is_dir()
            }
    })
}

/// Reads a manifest that is a regular file in a regular directory.
fn read_manifest(path: &Path) -> Option<(Vec<u8>, serde_json::Value)> {
    if !is_regular(path.parent()?, false) || !is_regular(path, true) {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    let value = serde_json::from_slice(&bytes).ok()?;
    Some((bytes, value))
}

fn validate_manifest(path: &Path, expected: &serde_json::Value) -> Result<(), String> {
    match read_manifest(path) {
        Some((_, actual)) if &actual == expected => Ok(()),
        _ => Err(UNEXPECTED_FILE.into()),
    }
}

fn is_missing(path: &Path) -> bool {
    matches!(fs::symlink_metadata(path), Err(error) if error.kind() == io::ErrorKind::NotFound)
}

/// The default value of the registration key in one hive and view. `None` when
/// the key does not exist; a key without a usable string is an unknown entry.
fn read_pointer(hive: &RegKey, registry: &str, view: u32) -> Result<Option<String>, String> {
    let key = match hive.open_subkey_with_flags(registry, KEY_READ | view) {
        Ok(key) => key,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(UNKNOWN_ENTRY.into()),
    };
    key_pointer(&key).map(Some)
}

fn key_pointer(key: &RegKey) -> Result<String, String> {
    let raw = key.get_raw_value("").map_err(|_| UNKNOWN_ENTRY)?;
    if raw.vtype != REG_SZ {
        return Err(UNKNOWN_ENTRY.into());
    }
    let path: String = key.get_value("").map_err(|_| UNKNOWN_ENTRY)?;
    if path.is_empty() {
        return Err(UNKNOWN_ENTRY.into());
    }
    Ok(path)
}

/// Accepts a pointer as "another Mind Place", or fails closed.
fn other_install(pointer: String) -> Result<OtherInstall, String> {
    let path = Path::new(&pointer);
    let on_disk = matches!(
        path.components().next(),
        Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_))
    );
    // Never touch the network on behalf of a registry value.
    if !on_disk || !path.is_absolute() || crate::import_commands::is_remote_drive(path) {
        return Err(UNKNOWN_ENTRY.into());
    }
    let mut digest = Sha256::new();
    digest.update((pointer.len() as u64).to_le_bytes());
    digest.update(pointer.as_bytes());
    if is_missing(path) {
        digest.update([0]);
    } else {
        let (bytes, value) = read_manifest(path).ok_or(UNKNOWN_ENTRY)?;
        if value["name"] != NATIVE_HOST_NAME || value["type"] != "stdio" {
            return Err(UNKNOWN_ENTRY.into());
        }
        digest.update([1]);
        digest.update(&bytes);
    }
    let token = digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    Ok(OtherInstall { pointer, token })
}

/// Reads both installation scopes in both registry views. A matching HKCU
/// pointer never excuses a foreign or broken HKLM pointer.
fn examine(
    roots: &RegistryRoots<'_>,
    registry: &str,
    allowed: &[PathBuf],
    expected: &serde_json::Value,
) -> Result<Found, String> {
    let ours = |pointer: &str| allowed.iter().any(|item| item == Path::new(pointer));
    let mut configured = None;
    for view in REGISTRY_VIEWS {
        match read_pointer(roots.machine, registry, view) {
            Ok(None) => {}
            Ok(Some(pointer))
                if ours(&pointer) && validate_manifest(Path::new(&pointer), expected).is_ok() =>
            {
                configured.get_or_insert(PathBuf::from(pointer));
            }
            _ => return Err(MACHINE_CONFLICT.into()),
        }
    }
    let mut pointers = Vec::new();
    for view in REGISTRY_VIEWS {
        pointers.push(read_pointer(roots.user, registry, view)?);
    }
    let mut other = None;
    let mut user = None;
    for pointer in pointers.iter().flatten() {
        let path = Path::new(pointer);
        if ours(pointer) && !is_missing(path) {
            validate_manifest(path, expected)?;
            user.get_or_insert(path.to_path_buf());
        } else {
            other = Some(other_install(pointer.clone())?);
        }
    }
    if let Some(other) = other {
        // One write must settle both views, so they have to agree first.
        if pointers[0] != pointers[1] {
            return Err(UNKNOWN_ENTRY.into());
        }
        return Ok(Found::Other(other));
    }
    Ok(user.or(configured).map_or(Found::Absent, Found::Ours))
}

/// The approved pointer, if any. Another installation is a conflict here.
fn inspect(
    roots: &RegistryRoots<'_>,
    registry: &str,
    allowed: &[PathBuf],
    expected: &serde_json::Value,
) -> Result<Option<PathBuf>, String> {
    match examine(roots, registry, allowed, expected)? {
        Found::Absent => Ok(None),
        Found::Ours(path) => Ok(Some(path)),
        Found::Other(_) => Err(OTHER_INSTALL.into()),
    }
}

fn publish_manifest(target: &Path, expected: &serde_json::Value) -> Result<(), String> {
    let parent = target.parent().ok_or(UNEXPECTED_FILE)?;
    if fs::symlink_metadata(parent).is_err() {
        fs::create_dir_all(parent).map_err(|_| WRITE_FAILED)?;
    }
    if !is_regular(parent, false) {
        return Err(UNEXPECTED_FILE.into());
    }
    if !is_missing(target) {
        return validate_manifest(target, expected);
    }
    let bytes = serde_json::to_vec_pretty(expected).map_err(|_| WRITE_FAILED)?;
    let mut staged = tempfile::NamedTempFile::new_in(parent).map_err(|_| WRITE_FAILED)?;
    staged.write_all(&bytes).map_err(|_| WRITE_FAILED)?;
    staged.as_file().sync_all().map_err(|_| WRITE_FAILED)?;
    // persist() would replace existing files. A concurrent/foreign file must
    // never be clobbered; only an independently validated existing one is safe.
    if let Err(error) = staged.persist_noclobber(target) {
        if error.error.kind() != io::ErrorKind::AlreadyExists {
            return Err(WRITE_FAILED.into());
        }
        validate_manifest(target, expected)?;
    }
    Ok(())
}

fn expected_manifest(host: &Path) -> Result<serde_json::Value, String> {
    mind_place_archive::native_host_manifest(host).map_err(|_| HOST_MISSING.to_owned())
}

fn register_at(
    roots: &RegistryRoots<'_>,
    registry: &str,
    target: &Path,
    host: &Path,
    browser: &str,
) -> Result<(), String> {
    let allowed = permitted_paths(target, browser)?;
    let expected = expected_manifest(host)?;
    if inspect(roots, registry, &allowed, &expected)?.is_some() {
        return Ok(());
    }
    publish_manifest(target, &expected)?;
    // Recheck after file creation; never use the file operation as authority
    // to overwrite a concurrently appearing or machine-scoped registration.
    if inspect(roots, registry, &allowed, &expected)?.is_some() {
        return Ok(());
    }
    let (key, disposition) = roots
        .user
        .create_subkey_with_flags(registry, KEY_READ | KEY_WRITE | KEY_WOW64_64KEY)
        .map_err(|_| WRITE_FAILED)?;
    if disposition != REG_CREATED_NEW_KEY {
        // The key appeared since preflight. Even if its default is absent, do
        // not take ownership of it or change an existing registration.
        return match inspect(roots, registry, &allowed, &expected)? {
            Some(_) => Ok(()),
            None => Err(CHANGED.into()),
        };
    }
    match key.get_raw_value("") {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        _ => return Err(CHANGED.into()),
    }
    key.set_value("", &target.display().to_string())
        .map_err(|_| WRITE_FAILED)?;
    // A parallel machine-scope or other-view conflict invalidates success.
    if inspect(roots, registry, &allowed, &expected)?.is_none() {
        return Err(CHANGED.into());
    }
    Ok(())
}

/// Points the browser at this installation instead of the one identified by
/// `token`. `before_write` runs after our manifest is in place and before the
/// final re-check (tests use it to change the registry in between).
fn replace_at(
    roots: &RegistryRoots<'_>,
    registry: &str,
    target: &Path,
    host: &Path,
    browser: &str,
    token: &str,
    before_write: &dyn Fn(),
) -> Result<(), String> {
    let allowed = permitted_paths(target, browser)?;
    let expected = expected_manifest(host)?;
    let confirmed = || match examine(roots, registry, &allowed, &expected)? {
        Found::Other(other) if other.token == token => Ok(Some(other)),
        // Already this installation: there is nothing left to replace.
        Found::Ours(_) => Ok(None),
        _ => Err(CHANGED.to_owned()),
    };
    if confirmed()?.is_none() {
        return Ok(());
    }
    publish_manifest(target, &expected)?;
    before_write();
    let Some(other) = confirmed()? else {
        return Ok(());
    };
    // Open only: a key that vanished is a change, not something to recreate.
    let key = roots
        .user
        .open_subkey_with_flags(registry, KEY_READ | KEY_WRITE | KEY_WOW64_64KEY)
        .map_err(|_| WRITE_FAILED)?;
    // The registry has no compare-and-swap; compare on the handle that writes.
    if key_pointer(&key).ok().as_ref() != Some(&other.pointer) {
        return Err(CHANGED.into());
    }
    let ours = target.display().to_string();
    key.set_value("", &ours).map_err(|_| WRITE_FAILED)?;
    if let Ok(Some(_)) = inspect(roots, registry, &allowed, &expected) {
        return Ok(());
    }
    // Something else changed at the same moment. Give back what was there,
    // unless a third writer already owns the value.
    if key_pointer(&key).ok().as_ref() == Some(&ours) {
        key.set_value("", &other.pointer)
            .map_err(|_| WRITE_FAILED)?;
    }
    Err(CHANGED.into())
}

/// What Settings may know about one browser's registration.
#[derive(Debug, PartialEq, Eq)]
pub enum Registration {
    Ours,
    /// Replaceable after confirmation; the token names this exact state.
    OtherInstall(String),
    /// Not registered, or a conflict that [`register`] explains with a code.
    None,
}

pub fn registration(target: &Path, host: &Path, browser: &str) -> Registration {
    let Some(registry) = registry_path(browser) else {
        return Registration::None;
    };
    with_roots(|roots| registration_at(roots, &registry, target, host, browser))
}

fn registration_at(
    roots: &RegistryRoots<'_>,
    registry: &str,
    target: &Path,
    host: &Path,
    browser: &str,
) -> Registration {
    let found = permitted_paths(target, browser).and_then(|allowed| {
        let expected = expected_manifest(host)?;
        examine(roots, registry, &allowed, &expected)
    });
    match found {
        Ok(Found::Ours(_)) => Registration::Ours,
        Ok(Found::Other(other)) => Registration::OtherInstall(other.token),
        _ => Registration::None,
    }
}

fn with_roots<T>(work: impl FnOnce(&RegistryRoots<'_>) -> T) -> T {
    let user = RegKey::predef(HKEY_CURRENT_USER);
    let machine = RegKey::predef(HKEY_LOCAL_MACHINE);
    work(&RegistryRoots {
        user: &user,
        machine: &machine,
    })
}

pub fn register(target: &Path, host: &Path, browser: &str) -> Result<(), String> {
    let registry = registry_path(browser).ok_or(UNSUPPORTED)?;
    let _guard = REGISTRATION_GATE
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    with_roots(|roots| register_at(roots, &registry, target, host, browser))
}

/// Owner-confirmed only. Never call this from [`register`].
pub fn replace(target: &Path, host: &Path, browser: &str, token: &str) -> Result<(), String> {
    let registry = registry_path(browser).ok_or(UNSUPPORTED)?;
    let _guard = REGISTRATION_GATE
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    with_roots(|roots| replace_at(roots, &registry, target, host, browser, token, &|| {}))
}

#[cfg(test)]
mod browser_registration_tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    const SHARED: &str = r"NativeMessagingHosts\com.mindplace.capture";
    const EDGE: &str = r"EdgeNativeMessagingHosts\com.mindplace.capture";

    struct Fixture {
        _dir: tempfile::TempDir,
        base: String,
        user: RegKey,
        machine: RegKey,
        host: PathBuf,
        manifest_dir: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let host = dir.path().join("bundled-capture-host.exe");
            fs::write(&host, b"synthetic executable only").unwrap();
            let base = format!(
                r"Software\MindPlace_BRAVE_REG_01_Tests\{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            );
            let hive = RegKey::predef(HKEY_CURRENT_USER);
            let (user, _) = hive.create_subkey(format!(r"{base}\user")).unwrap();
            let (machine, _) = hive.create_subkey(format!(r"{base}\machine")).unwrap();
            Self {
                manifest_dir: dir.path().join("native-host"),
                _dir: dir,
                base,
                user,
                machine,
                host,
            }
        }
        fn roots(&self) -> RegistryRoots<'_> {
            RegistryRoots {
                user: &self.user,
                machine: &self.machine,
            }
        }
        fn target(&self, browser: &str) -> PathBuf {
            self.manifest_dir.join(format!("{browser}.json"))
        }
        fn register(&self, browser: &str) -> Result<(), String> {
            let registry = if browser == "edge" { EDGE } else { SHARED };
            register_at(
                &self.roots(),
                registry,
                &self.target(browser),
                &self.host,
                browser,
            )
        }
        /// The token the UI would hold after showing the current state.
        fn offered(&self, browser: &str) -> Option<String> {
            let registry = if browser == "edge" { EDGE } else { SHARED };
            match registration_at(
                &self.roots(),
                registry,
                &self.target(browser),
                &self.host,
                browser,
            ) {
                Registration::OtherInstall(token) => Some(token),
                _ => None,
            }
        }
        fn replace(&self, browser: &str, token: &str, before: &dyn Fn()) -> Result<(), String> {
            let registry = if browser == "edge" { EDGE } else { SHARED };
            replace_at(
                &self.roots(),
                registry,
                &self.target(browser),
                &self.host,
                browser,
                token,
                before,
            )
        }
        /// A manifest from another Mind Place folder, with its own helper path.
        fn other_manifest(&self, folder: &str) -> PathBuf {
            let path = self._dir.path().join(folder).join("chrome.json");
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let mut value = mind_place_archive::native_host_manifest(&self.host).unwrap();
            value["path"] = serde_json::json!("C:\\old\\mind-place-capture-host.exe");
            fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
            path
        }
        fn visible(&self, browser: &str) -> bool {
            let registry = if browser == "edge" { EDGE } else { SHARED };
            let expected = mind_place_archive::native_host_manifest(&self.host).unwrap();
            inspect(
                &self.roots(),
                registry,
                &permitted_paths(&self.target(browser), browser).unwrap(),
                &expected,
            )
            .ok()
            .flatten()
            .is_some()
        }
        fn put(&self, machine: bool, registry: &str, path: &Path) {
            let root = if machine { &self.machine } else { &self.user };
            let (key, _) = root.create_subkey(registry).unwrap();
            key.set_value("", &path.display().to_string()).unwrap();
        }
        fn pointer(&self, registry: &str) -> String {
            self.user
                .open_subkey(registry)
                .unwrap()
                .get_value("")
                .unwrap()
        }
        fn expected_file(&self, path: &Path) {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let expected = mind_place_archive::native_host_manifest(&self.host).unwrap();
            fs::write(path, serde_json::to_vec_pretty(&expected).unwrap()).unwrap();
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = RegKey::predef(HKEY_CURRENT_USER).delete_subkey_all(&self.base);
        }
    }

    #[test]
    fn shared_chrome_brave_lookup_and_independent_edge_key() {
        assert_eq!(registry_path("chrome"), registry_path("brave"));
        assert_ne!(registry_path("chrome"), registry_path("edge"));
        assert_eq!(registry_path("opera"), None);
    }

    #[test]
    fn chrome_then_brave_retains_pointer_and_manifest_bytes() {
        let fixture = Fixture::new();
        fixture.register("chrome").unwrap();
        let original = fs::read(fixture.target("chrome")).unwrap();
        let pointer = fixture.pointer(SHARED);
        fixture.register("brave").unwrap();
        assert!(fixture.visible("brave") && fixture.visible("chrome"));
        assert_eq!(fixture.pointer(SHARED), pointer);
        assert_eq!(fs::read(fixture.target("chrome")).unwrap(), original);
        assert!(!fixture.target("brave").exists());
    }

    #[test]
    fn brave_then_chrome_retains_original_pointer() {
        let fixture = Fixture::new();
        fixture.register("brave").unwrap();
        let pointer = fixture.pointer(SHARED);
        fixture.register("chrome").unwrap();
        assert!(fixture.visible("brave") && fixture.visible("chrome"));
        assert_eq!(fixture.pointer(SHARED), pointer);
        assert!(!fixture.target("chrome").exists());
    }

    #[test]
    fn valid_preexisting_manifest_preserved_and_unregistration_reversible() {
        let fixture = Fixture::new();
        let target = fixture.target("chrome");
        fixture.expected_file(&target);
        let bytes = fs::read(&target).unwrap();
        fixture.register("chrome").unwrap();
        assert_eq!(fs::read(&target).unwrap(), bytes);
        fixture.user.delete_subkey_all(SHARED).unwrap();
        assert!(!fixture.visible("brave"));
        fixture.register("brave").unwrap();
        assert_eq!(
            fixture.pointer(SHARED),
            fixture.target("brave").display().to_string()
        );
        assert_eq!(fs::read(&target).unwrap(), bytes);
    }

    #[test]
    fn refuse_foreign_pointer_even_if_json_matches_without_mutation() {
        let fixture = Fixture::new();
        let foreign = fixture._dir.path().join("foreign.json");
        fixture.expected_file(&foreign);
        fixture.put(false, SHARED, &foreign);
        let old = fs::read(&foreign).unwrap();
        assert!(fixture.register("brave").is_err());
        assert!(!fixture.visible("brave"));
        assert_eq!(fixture.pointer(SHARED), foreign.display().to_string());
        assert_eq!(fs::read(&foreign).unwrap(), old);
        assert!(!fixture.target("brave").exists());
    }

    #[test]
    fn machine_conflict_blocks_matching_user_registration() {
        let fixture = Fixture::new();
        fixture.register("chrome").unwrap();
        let pointer = fixture.pointer(SHARED);
        fixture.put(
            true,
            SHARED,
            &fixture._dir.path().join("foreign-machine.json"),
        );
        assert!(fixture.register("brave").is_err());
        assert!(!fixture.visible("chrome"));
        assert_eq!(fixture.pointer(SHARED), pointer);
    }

    #[test]
    fn absent_or_malformed_or_wrong_origin_or_wrong_executable_fails_closed() {
        for mutation in ["missing", "malformed", "origin", "binary"] {
            let fixture = Fixture::new();
            let target = fixture.target("chrome");
            fixture.expected_file(&target);
            if mutation == "missing" {
                fs::remove_file(&target).unwrap();
            }
            if mutation == "malformed" {
                fs::write(&target, b"{not-json").unwrap();
            }
            if mutation == "origin" || mutation == "binary" {
                let mut value: serde_json::Value =
                    serde_json::from_slice(&fs::read(&target).unwrap()).unwrap();
                let field = if mutation == "origin" {
                    "allowed_origins"
                } else {
                    "path"
                };
                value[field] = if mutation == "origin" {
                    serde_json::json!(["chrome-extension://foreign/"])
                } else {
                    serde_json::json!("C:\\foreign.exe")
                };
                fs::write(&target, serde_json::to_vec(&value).unwrap()).unwrap();
            }
            fixture.put(false, SHARED, &target);
            assert!(!fixture.visible("brave"), "{mutation}");
            assert!(fixture.register("brave").is_err(), "{mutation}");
            assert!(!fixture.target("brave").exists(), "{mutation}");
        }
    }

    #[test]
    fn non_string_and_empty_registry_values_are_conflicts() {
        let fixture = Fixture::new();
        let (key, _) = fixture.user.create_subkey(SHARED).unwrap();
        key.set_value("", &7u32).unwrap();
        assert!(fixture.register("chrome").is_err());
        assert!(!fixture.visible("chrome"));

        let fixture = Fixture::new();
        fixture.put(false, SHARED, Path::new(""));
        assert!(fixture.register("brave").is_err());
        assert!(!fixture.visible("brave"));
    }

    #[test]
    fn preexisting_malformed_target_is_never_overwritten_and_edge_is_independent() {
        let fixture = Fixture::new();
        let target = fixture.target("chrome");
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(&target, b"foreign-missing-json").unwrap();
        assert!(fixture.register("chrome").is_err());
        assert_eq!(fs::read(&target).unwrap(), b"foreign-missing-json");
        fixture.register("edge").unwrap();
        assert!(fixture.visible("edge"));
        assert!(!fixture.visible("chrome"));
    }

    fn code(result: Result<(), String>) -> String {
        let error = result.unwrap_err();
        assert!(!error.contains('\\'), "no path in {error}");
        error.split(':').next().unwrap().to_owned()
    }

    #[test]
    fn confirmed_replace_switches_chrome_and_brave_and_keeps_the_other_manifest() {
        let fixture = Fixture::new();
        let other = fixture.other_manifest("old-install");
        let old = fs::read(&other).unwrap();
        fixture.put(false, SHARED, &other);
        let token = fixture.offered("chrome").unwrap();
        assert_eq!(fixture.offered("brave").as_ref(), Some(&token));
        assert!(!token.contains("old-install"));
        fixture.replace("chrome", &token, &|| {}).unwrap();
        assert!(fixture.visible("chrome") && fixture.visible("brave"));
        assert_eq!(
            fixture.pointer(SHARED),
            fixture.target("chrome").display().to_string()
        );
        assert_eq!(fs::read(&other).unwrap(), old);
        // The same confirmation again, or for the browser sharing the key, changes nothing.
        let pointer = fixture.pointer(SHARED);
        fixture.replace("brave", &token, &|| {}).unwrap();
        assert_eq!(fixture.pointer(SHARED), pointer);
        assert!(!fixture.target("brave").exists());
        assert_eq!(fixture.offered("edge"), None);
    }

    #[test]
    fn without_confirmation_register_names_the_state_and_changes_nothing() {
        let fixture = Fixture::new();
        let other = fixture.other_manifest("old-install");
        fixture.put(false, SHARED, &other);
        assert!(fixture.offered("chrome").is_some());
        assert_eq!(code(fixture.register("chrome")), "MP_BROWSER_OTHER_INSTALL");
        assert_eq!(fixture.pointer(SHARED), other.display().to_string());
        assert!(!fixture.manifest_dir.exists());
    }

    #[test]
    fn a_missing_old_manifest_can_be_replaced_wherever_it_was() {
        let fixture = Fixture::new();
        let gone = fixture._dir.path().join("removed").join("chrome.json");
        fixture.put(false, SHARED, &gone);
        let token = fixture.offered("brave").unwrap();
        fixture.replace("brave", &token, &|| {}).unwrap();
        assert!(fixture.visible("chrome"));
        assert!(!gone.parent().unwrap().exists());

        let fixture = Fixture::new();
        fixture.put(false, SHARED, &fixture.target("chrome"));
        let token = fixture.offered("chrome").unwrap();
        fixture.replace("chrome", &token, &|| {}).unwrap();
        assert!(fixture.visible("chrome"));
    }

    #[test]
    fn a_state_that_changed_after_the_confirmation_is_not_replaced() {
        // The pointer moved to a third installation before the call.
        let fixture = Fixture::new();
        let other = fixture.other_manifest("old-install");
        let third = fixture.other_manifest("third-install");
        fixture.put(false, SHARED, &other);
        let token = fixture.offered("chrome").unwrap();
        fixture.put(false, SHARED, &third);
        assert_eq!(
            code(fixture.replace("chrome", &token, &|| {})),
            "MP_BROWSER_CHANGED"
        );
        assert!(!fixture.manifest_dir.exists());
        // ... or during the call, just before the write.
        fixture.put(false, SHARED, &other);
        assert_eq!(
            code(fixture.replace("chrome", &token, &|| fixture.put(false, SHARED, &third))),
            "MP_BROWSER_CHANGED"
        );
        assert_eq!(fixture.pointer(SHARED), third.display().to_string());
        // Same pointer, different manifest.
        fixture.put(false, SHARED, &other);
        let mut bytes = fs::read(&other).unwrap();
        bytes.push(b'\n');
        fs::write(&other, bytes).unwrap();
        assert_eq!(
            code(fixture.replace("chrome", &token, &|| {})),
            "MP_BROWSER_CHANGED"
        );
        // The registration was removed: that is not what was confirmed either.
        fixture.user.delete_subkey_all(SHARED).unwrap();
        assert_eq!(
            code(fixture.replace("chrome", &token, &|| {})),
            "MP_BROWSER_CHANGED"
        );
        assert!(fixture.user.open_subkey(SHARED).is_err());
    }

    #[test]
    fn a_machine_conflict_is_never_offered_or_replaced() {
        let fixture = Fixture::new();
        let other = fixture.other_manifest("old-install");
        fixture.put(false, SHARED, &other);
        let token = fixture.offered("chrome").unwrap();
        let machine = || fixture.put(true, SHARED, &other);
        assert_eq!(
            code(fixture.replace("chrome", &token, &machine)),
            "MP_BROWSER_MACHINE_CONFLICT"
        );
        assert_eq!(fixture.offered("chrome"), None);
        assert_eq!(
            code(fixture.replace("chrome", &token, &|| {})),
            "MP_BROWSER_MACHINE_CONFLICT"
        );
        assert_eq!(
            code(fixture.register("chrome")),
            "MP_BROWSER_MACHINE_CONFLICT"
        );
        assert_eq!(fixture.pointer(SHARED), other.display().to_string());
    }

    #[test]
    fn unrecognized_entries_are_never_offered() {
        let fixture = Fixture::new();
        let dir = fixture._dir.path().to_path_buf();
        let not_ours = dir.join("not-ours.json");
        fs::write(&not_ours, br#"{"name":"com.example.other","type":"stdio"}"#).unwrap();
        let broken = dir.join("broken.json");
        fs::write(&broken, b"{not-json").unwrap();
        let folder = dir.join("folder.json");
        fs::create_dir(&folder).unwrap();
        for pointer in [
            not_ours.as_path(),
            broken.as_path(),
            folder.as_path(),
            Path::new("relative.json"),
            Path::new(r"\\server\share\chrome.json"),
            Path::new(""),
        ] {
            fixture.put(false, SHARED, pointer);
            assert_eq!(fixture.offered("chrome"), None, "{pointer:?}");
            assert_eq!(code(fixture.register("chrome")), "MP_BROWSER_UNKNOWN_ENTRY");
        }
        let (key, _) = fixture.user.create_subkey(SHARED).unwrap();
        key.set_value("", &7u32).unwrap();
        assert_eq!(fixture.offered("chrome"), None);
        assert_eq!(code(fixture.register("chrome")), "MP_BROWSER_UNKNOWN_ENTRY");
    }

    #[test]
    fn an_other_install_behind_a_junction_is_not_offered() {
        let fixture = Fixture::new();
        fixture.other_manifest("real");
        let link = fixture._dir.path().join("link");
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(fixture._dir.path().join("real"))
            .output()
            .unwrap();
        assert!(made.status.success());
        fixture.put(false, SHARED, &link.join("chrome.json"));
        assert_eq!(fixture.offered("chrome"), None);
        assert_eq!(code(fixture.register("chrome")), "MP_BROWSER_UNKNOWN_ENTRY");
        fs::remove_dir(&link).unwrap();
    }

    #[test]
    fn an_unexpected_file_in_our_own_place_blocks_the_replace() {
        let fixture = Fixture::new();
        let other = fixture.other_manifest("old-install");
        fixture.put(false, SHARED, &other);
        let token = fixture.offered("chrome").unwrap();
        fs::create_dir_all(&fixture.manifest_dir).unwrap();
        fs::write(fixture.target("chrome"), b"something else").unwrap();
        assert_eq!(
            code(fixture.replace("chrome", &token, &|| {})),
            "MP_BROWSER_UNEXPECTED_FILE"
        );
        assert_eq!(
            fs::read(fixture.target("chrome")).unwrap(),
            b"something else"
        );
        assert_eq!(fixture.pointer(SHARED), other.display().to_string());
    }
}
