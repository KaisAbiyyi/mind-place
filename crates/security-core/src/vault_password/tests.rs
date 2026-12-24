use super::*;
use crate::test_secrets::{accented, letters};
use crate::vault::legacy_manifest;
use std::sync::OnceLock;

/// The same value for the whole test run.
fn old() -> &'static [u8] {
    static OLD: OnceLock<Vec<u8>> = OnceLock::new();
    OLD.get_or_init(|| letters(22))
}
fn new() -> &'static [u8] {
    static NEW: OnceLock<Vec<u8>> = OnceLock::new();
    NEW.get_or_init(|| letters(23))
}
const STEPS: [Step; 6] = [
    Step::JournalStaged,
    Step::JournalPublished,
    Step::VaultStaged,
    Step::VaultReplaced,
    Step::ConfigStaged,
    Step::ConfigReplaced,
];

struct Profile {
    _home: tempfile::TempDir,
    config: PathBuf,
    root: PathBuf,
    recovery: RecoverySecret,
    vault: CryptoVault,
    manifest: VaultManifest,
}

impl Profile {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let config = home.path().join("security-v1.json");
        let root = home.path().join("encrypted-vault-v1");
        let gate = SecurityGate::open(&config).unwrap();
        gate.initialize(old()).unwrap();
        let lease = gate.require_unlocked().unwrap();
        let (vault, recovery, unbound) = CryptoVault::provision(&gate, lease).unwrap();
        let manifest = vault.bind_password(&unbound, old()).unwrap();
        manifest.persist_new(&root).unwrap();
        Self {
            _home: home,
            config,
            root,
            recovery,
            vault,
            manifest,
        }
    }

    /// The same profile as an earlier build left it: a DPAPI-only file.
    #[cfg(windows)]
    fn legacy() -> Self {
        let profile = Self::new();
        let older = legacy_manifest(&profile.vault, &profile.manifest);
        fs::write(profile.vault_file(), serde_json::to_vec(&older).unwrap()).unwrap();
        profile
    }

    fn vault_file(&self) -> PathBuf {
        self.root.join(VAULT_FILE)
    }

    fn bytes(&self) -> (Vec<u8>, Vec<u8>) {
        (
            fs::read(&self.config).unwrap(),
            fs::read(self.vault_file()).unwrap(),
        )
    }

    /// A restart of the app.
    fn gate(&self) -> SecurityGate {
        SecurityGate::open(&self.config).unwrap()
    }

    fn unlocked(&self, password: &[u8]) -> (SecurityGate, UnlockLease) {
        let gate = self.gate();
        gate.unlock(password).unwrap();
        let lease = gate.require_unlocked().unwrap();
        (gate, lease)
    }

    /// The order the desktop uses: finish, check the password, open the vault.
    fn works(&self, password: &[u8]) -> bool {
        let gate = self.gate();
        gate.finish_password_change(&self.root).unwrap();
        if gate.unlock(password).is_err() {
            // Then it must not open the vault file either.
            let manifest = VaultManifest::read(&self.root).unwrap();
            assert!(CryptoVault::unwrap_password(&manifest, password).is_err());
            return false;
        }
        let lease = gate.require_unlocked().unwrap();
        let opened = gate.open_vault(lease, password, &self.root).unwrap();
        assert!(opened.same_key(&self.vault));
        true
    }

    fn assert_upgraded(&self) {
        let manifest = VaultManifest::read(&self.root).unwrap();
        assert_eq!(manifest.format_version, FORMAT_VERSION);
        assert!(manifest.windows_dpapi_wrapped_dek_b64.is_none());
        assert_eq!(
            manifest.recovery_wrapped_dek_b64,
            self.manifest.recovery_wrapped_dek_b64
        );
        assert_eq!(
            read_config(&self.config).unwrap().vault_format,
            Some(FORMAT_VERSION)
        );
        assert_no_leftovers(self);
    }
}

fn assert_no_leftovers(profile: &Profile) {
    let names = |folder: &Path| -> Vec<String> {
        fs::read_dir(folder)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect()
    };
    for name in names(profile.config.parent().unwrap()) {
        assert!(
            !name.starts_with(STAGE_PREFIX) && name != JOURNAL_NAME,
            "{name}"
        );
    }
    assert_eq!(names(&profile.root), [VAULT_FILE]);
}

fn crash_at(step: Step) -> impl FnMut(Step) -> Result<()> {
    move |reached| {
        if reached == step {
            Err(SecurityError::Io(std::io::Error::other("synthetic crash")))
        } else {
            Ok(())
        }
    }
}

#[cfg(windows)]
#[test]
fn a_dpapi_only_vault_is_rewrapped_at_the_next_unlock() {
    let profile = Profile::legacy();
    // A wrong password re-wraps nothing.
    let before = profile.bytes();
    let gate = profile.gate();
    assert!(gate.unlock(new()).is_err());
    assert_eq!(profile.bytes(), before);

    assert!(profile.works(old()));
    profile.assert_upgraded();
    // No copy of the DPAPI-only wrap remains anywhere in the profile.
    let old_wrap = serde_json::from_slice::<VaultManifest>(&before.1)
        .unwrap()
        .windows_dpapi_wrapped_dek_b64
        .unwrap();
    for bytes in [profile.bytes().0, profile.bytes().1] {
        assert!(!String::from_utf8(bytes).unwrap().contains(&old_wrap));
    }
}

#[cfg(windows)]
#[test]
fn a_crash_at_every_step_of_the_rewrap_keeps_the_password_working() {
    for step in STEPS {
        let profile = Profile::legacy();
        let (gate, lease) = profile.unlocked(old());
        assert!(gate
            .open_vault_with(lease, old(), &profile.root, &mut crash_at(step))
            .is_err());
        assert!(profile.works(old()), "{step:?}");
        assert!(!profile.works(new()), "{step:?}");
        profile.assert_upgraded();
    }
}

#[test]
fn a_crash_at_every_step_of_a_change_leaves_exactly_one_password() {
    for step in STEPS {
        let profile = Profile::new();
        let (gate, lease) = profile.unlocked(old());
        assert!(gate
            .change_password_with(
                lease,
                old(),
                new(),
                Some(&profile.root),
                &mut crash_at(step)
            )
            .is_err());
        // Only an unpublished journal keeps the old password.
        let decided = step != Step::JournalStaged;
        assert_eq!(profile.works(new()), decided, "{step:?}");
        assert_eq!(profile.works(old()), !decided, "{step:?}");
    }
}

#[test]
fn a_crash_at_every_step_of_a_reset_leaves_exactly_one_password() {
    for step in STEPS {
        let profile = Profile::new();
        let gate = profile.gate();
        assert!(gate
            .reset_password_with(&profile.recovery, new(), &profile.root, &mut crash_at(step))
            .is_err());
        let decided = step != Step::JournalStaged;
        assert_eq!(profile.works(new()), decided, "{step:?}");
        assert_eq!(profile.works(old()), !decided, "{step:?}");
        assert!(gate.status().locked);
    }
}

#[test]
fn an_error_after_the_decision_is_finished_at_once() {
    let profile = Profile::new();
    let (gate, lease) = profile.unlocked(old());
    let epoch = gate.status().epoch;
    gate.healed(Some(&profile.root), |checkpoint| {
        let mut crash = crash_at(Step::VaultReplaced);
        gate.change_password_with(lease, old(), new(), Some(&profile.root), &mut |step| {
            checkpoint(step)?;
            crash(step)
        })
    })
    .unwrap();
    assert_no_leftovers(&profile);
    assert_eq!(gate.status().epoch, epoch);
    assert!(profile.works(new()) && !profile.works(old()));
}

/// A journal for `new()` stays behind, as when finishing it failed twice.
fn pending_change() -> (Profile, SecurityGate, UnlockLease) {
    let profile = Profile::new();
    let (gate, lease) = profile.unlocked(old());
    assert!(gate
        .change_password_with(
            lease,
            old(),
            new(),
            Some(&profile.root),
            &mut crash_at(Step::JournalPublished),
        )
        .is_err());
    assert!(gate.journal_path().exists());
    (profile, gate, lease)
}

#[test]
fn a_refused_attempt_never_reports_an_older_pending_change_as_its_own() {
    let other = letters(24);
    let (profile, gate, lease) = pending_change();
    assert!(matches!(
        gate.change_password(lease, &letters(24), &other, Some(&profile.root)),
        Err(SecurityError::InvalidCredentials)
    ));
    // The older change is still finished, and only its password works.
    assert_no_leftovers(&profile);
    assert!(profile.works(new()) && !profile.works(old()) && !profile.works(&other));

    let (profile, gate, lease) = pending_change();
    assert!(matches!(
        gate.change_password(lease, old(), &letters(11), Some(&profile.root)),
        Err(SecurityError::WeakSecret)
    ));
    assert_no_leftovers(&profile);
    assert!(profile.works(new()) && !profile.works(old()));

    let (profile, gate, _) = pending_change();
    assert!(matches!(
        gate.reset_password_with_recovery(&profile.recovery, &letters(11), &profile.root),
        Err(SecurityError::WeakSecret)
    ));
    assert_no_leftovers(&profile);
    assert!(profile.works(new()) && !profile.works(old()));
}

#[test]
fn change_password_replaces_both_and_refuses_bad_input() {
    let profile = Profile::new();
    let (gate, lease) = profile.unlocked(old());
    let before = profile.bytes();
    assert!(matches!(
        gate.change_password(lease, &letters(24), new(), Some(&profile.root)),
        Err(SecurityError::InvalidCredentials)
    ));
    assert!(matches!(
        gate.change_password(lease, old(), &letters(11), Some(&profile.root)),
        Err(SecurityError::WeakSecret)
    ));
    assert_eq!(profile.bytes(), before);
    gate.change_password(lease, old(), new(), Some(&profile.root))
        .unwrap();
    // The session stays open under the same epoch.
    gate.validate_lease(lease).unwrap();
    assert!(profile.works(new()) && !profile.works(old()));
    profile.assert_upgraded();
    gate.lock();
    assert!(matches!(
        gate.change_password(lease, new(), old(), Some(&profile.root)),
        Err(SecurityError::Locked)
    ));
    assert!(gate.status().locked);
}

#[test]
fn recovery_resets_the_password_on_another_computer() {
    let profile = Profile::new();
    // Another Windows account: the protected blob cannot be opened here.
    let mut moved = profile.manifest.clone();
    moved.password_wrap.as_mut().unwrap().protected_dek_b64 =
        base64::Engine::encode(&base64::engine::general_purpose::STANDARD, [7u8; 230]);
    fs::write(profile.vault_file(), serde_json::to_vec(&moved).unwrap()).unwrap();
    let (gate, lease) = profile.unlocked(old());
    assert!(matches!(
        gate.open_vault(lease, old(), &profile.root),
        Err(SecurityError::Crypto)
    ));
    let gate = profile.gate();
    gate.reset_password_with_recovery(&profile.recovery, new(), &profile.root)
        .unwrap();
    assert!(gate.status().locked);
    assert!(profile.works(new()) && !profile.works(old()));
    profile.assert_upgraded();
}

#[test]
fn a_wrong_recovery_code_changes_nothing_and_is_limited() {
    let profile = Profile::new();
    let before = profile.bytes();
    let wrong = RecoverySecret::from_exported_bytes([9u8; 32]);
    let gate = profile.gate();
    for _ in 0..3 {
        assert!(matches!(
            gate.reset_password_with_recovery(&wrong, new(), &profile.root),
            Err(SecurityError::InvalidCredentials)
        ));
    }
    assert!(matches!(
        gate.reset_password_with_recovery(&profile.recovery, new(), &profile.root),
        Err(SecurityError::RateLimited { .. })
    ));
    assert!(matches!(
        gate.unlock(old()),
        Err(SecurityError::RateLimited { .. })
    ));
    assert_eq!(profile.bytes(), before);
    assert_no_leftovers(&profile);
}

#[test]
fn an_older_file_is_refused_once_the_new_format_was_seen() {
    let profile = Profile::new();
    assert!(profile.works(old()));
    let older = legacy_manifest(&profile.vault, &profile.manifest);
    fs::write(profile.vault_file(), serde_json::to_vec(&older).unwrap()).unwrap();
    let (gate, lease) = profile.unlocked(old());
    assert!(matches!(
        gate.open_vault(lease, old(), &profile.root),
        Err(SecurityError::VaultDowngrade)
    ));
    let gate = profile.gate();
    assert!(matches!(
        gate.reset_password_with_recovery(&profile.recovery, new(), &profile.root),
        Err(SecurityError::VaultDowngrade)
    ));
}

#[test]
fn a_damaged_or_foreign_journal_fails_closed() {
    let profile = Profile::new();
    let other = Profile::new();
    let before = profile.bytes();
    let journal = profile.gate().journal_path();
    let foreign = serde_json::to_vec(&Journal {
        format_version: JOURNAL_VERSION,
        security: encrypted_config(new()).unwrap(),
        vault: other.manifest.clone(),
    })
    .unwrap();
    for bytes in [&foreign[..], &foreign[..foreign.len() / 2], b"{}"] {
        fs::write(&journal, bytes).unwrap();
        assert!(profile
            .gate()
            .finish_password_change(&profile.root)
            .is_err());
        assert_eq!(profile.bytes(), before);
    }
}

#[test]
fn an_older_short_password_still_unlocks_but_new_ones_need_twelve() {
    let home = tempfile::tempdir().unwrap();
    // An old 8-character PIN, and new ones of 11 and 12 characters.
    let (pin, eleven, twelve) = (letters(8), letters(11), letters(12));
    let config = home.path().join("security-v1.json");
    fs::write(
        &config,
        serde_json::to_vec(&new_config(&pin).unwrap()).unwrap(),
    )
    .unwrap();
    let gate = SecurityGate::open(&config).unwrap();
    gate.unlock(&pin).unwrap();
    let lease = gate.require_unlocked().unwrap();
    assert!(matches!(
        gate.change_password(lease, &pin, &eleven, None),
        Err(SecurityError::WeakSecret)
    ));
    // Characters count, not bytes.
    assert!(matches!(
        gate.change_password(lease, &pin, &accented(6), None),
        Err(SecurityError::WeakSecret)
    ));
    gate.change_password(lease, &pin, &twelve, None).unwrap();
    gate.lock();
    assert!(gate.unlock(&pin).is_err());
    gate.unlock(&twelve).unwrap();
    assert!(matches!(
        SecurityGate::open(home.path().join("other.json"))
            .unwrap()
            .initialize(&eleven),
        Err(SecurityError::WeakSecret)
    ));
}

#[test]
fn use_postpones_idleness_only_while_unlocked() {
    let profile = Profile::new();
    let gate = profile.gate();
    assert_eq!(gate.idle_for(std::time::Instant::now()), None);
    gate.unlock(old()).unwrap();
    let later = std::time::Instant::now() + Duration::from_secs(3600);
    assert!(gate.idle_for(later).unwrap() > Duration::from_secs(3500));
    std::thread::sleep(Duration::from_millis(30));
    let before = gate.idle_for(std::time::Instant::now()).unwrap();
    gate.note_use();
    assert!(gate.idle_for(std::time::Instant::now()).unwrap() < before);
    gate.lock();
    assert_eq!(gate.idle_for(later), None);
}
