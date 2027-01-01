use super::super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
struct FakeOpenServiceSnapshot {
    installed: bool,
    running: bool,
}

struct FakeMigrationBackend {
    operations: Vec<&'static str>,
    backup_valid: bool,
    verification: MigrationVerification,
    fail_at: Option<&'static str>,
    legacy_stopped: bool,
    legacy_removed: bool,
    open_service_installed: bool,
    restart_pending: bool,
    smoke_records_injections: bool,
}

impl Default for FakeMigrationBackend {
    fn default() -> Self {
        Self {
            operations: Vec::new(),
            backup_valid: true,
            verification: MigrationVerification::fully_verified(),
            fail_at: None,
            legacy_stopped: false,
            legacy_removed: false,
            open_service_installed: false,
            restart_pending: false,
            smoke_records_injections: false,
        }
    }
}

impl FakeMigrationBackend {
    fn operation(&mut self, name: &'static str) -> Result<(), String> {
        self.operations.push(name);
        if self.fail_at == Some(name) {
            Err(format!("{name} failed"))
        } else {
            Ok(())
        }
    }
}

impl MigrationBackend for FakeMigrationBackend {
    type OpenServiceSnapshot = FakeOpenServiceSnapshot;

    fn restart_is_pending(&mut self) -> bool {
        self.restart_pending
    }

    fn prepare_legacy_backup(&mut self) -> Result<(), ActionFailure> {
        self.operation("prepare-backup")
            .map_err(ActionFailure::from)
    }

    fn legacy_backup_is_valid(&mut self) -> bool {
        self.operations.push("validate-backup");
        self.backup_valid
    }

    fn capture_open_service(&mut self) -> Result<Self::OpenServiceSnapshot, String> {
        self.operation("capture-open-service")?;
        Ok(FakeOpenServiceSnapshot {
            installed: false,
            running: false,
        })
    }

    fn stop_legacy(&mut self) -> Result<(), String> {
        self.operation("stop-legacy")?;
        self.legacy_stopped = true;
        Ok(())
    }

    fn retire_legacy_at_restart(&mut self) -> Result<(), String> {
        self.operation("retire-legacy-at-restart")
    }

    fn register_open_service(
        &mut self,
        _snapshot: &Self::OpenServiceSnapshot,
    ) -> Result<(), String> {
        self.operation("register-open-service")?;
        self.open_service_installed = true;
        Ok(())
    }

    fn retire_restored_legacy(&mut self) -> Result<(), String> {
        self.operation("retire-restored-legacy")
    }

    fn cancel_legacy_retirement(&mut self) -> Result<(), String> {
        self.operation("cancel-legacy-retirement")
    }

    fn publish_profile(
        &mut self,
        _snapshot: &Self::OpenServiceSnapshot,
        _profile: &[u8],
    ) -> Result<(), String> {
        self.operation("publish-profile")
    }

    fn activate_open_service(
        &mut self,
        _snapshot: &Self::OpenServiceSnapshot,
    ) -> Result<(), String> {
        self.operation("activate-open-service")?;
        self.open_service_installed = true;
        Ok(())
    }

    fn strict_ready(&mut self, _expected_digest: &str) -> Result<bool, String> {
        self.operation("verify-ready")?;
        Ok(self.verification.scm_running_ready && self.verification.active_digest_match)
    }

    fn verify_injection_smoke(&mut self, _expected_digest: &str) -> Result<bool, String> {
        self.operation("verify-injection-smoke")?;
        if self.smoke_records_injections {
            self.verification.telemetry_verified = true;
        }
        Ok(self.verification.telemetry_verified)
    }

    fn complete_migration(&mut self, _snapshot: &Self::OpenServiceSnapshot) -> Result<(), String> {
        self.operation("complete-migration")
    }

    fn rollback_open_service(
        &mut self,
        snapshot: &Self::OpenServiceSnapshot,
    ) -> Result<(), ActionFailure> {
        self.operation("rollback-open-service")
            .map_err(ActionFailure::from)?;
        self.open_service_installed = snapshot.installed;
        Ok(())
    }

    fn restore_legacy(&mut self) -> Result<(), String> {
        self.operation("restore-legacy")?;
        self.legacy_stopped = false;
        self.legacy_removed = false;
        Ok(())
    }

    fn removal_verification(
        &mut self,
        _expected_digest: &str,
    ) -> Result<MigrationVerification, String> {
        self.operation("verify-removal")?;
        Ok(self.verification)
    }

    fn remove_legacy(&mut self) -> Result<(), String> {
        self.operation("remove-legacy")?;
        self.legacy_removed = true;
        Ok(())
    }
}

#[test]
fn migration_stops_but_never_removes_the_legacy_service() {
    let mut backend = FakeMigrationBackend::default();

    migrate_from_legacy(&mut backend, b"[General]\r\nGammaMode=0\r\n").unwrap();

    assert_eq!(
        backend.operations,
        [
            "prepare-backup",
            "validate-backup",
            "capture-open-service",
            "stop-legacy",
            "publish-profile",
            "activate-open-service",
            "verify-ready",
            "verify-injection-smoke",
            "complete-migration",
        ]
    );
    assert!(backend.legacy_stopped);
    assert!(!backend.legacy_removed);
}

#[test]
fn migration_at_restart_installs_the_new_service_without_touching_the_running_one() {
    let mut backend = FakeMigrationBackend::default();

    migrate_from_legacy_at_restart(&mut backend, b"[General]\r\nGammaMode=0\r\n").unwrap();

    assert_eq!(
        backend.operations,
        [
            "prepare-backup",
            "validate-backup",
            "capture-open-service",
            "retire-legacy-at-restart",
            "publish-profile",
            "register-open-service",
            "complete-migration",
        ]
    );
    assert!(backend.open_service_installed);
    assert!(!backend.legacy_stopped);
}

#[test]
fn a_failed_migration_at_restart_never_stops_the_legacy_service_while_rolling_back() {
    for stage in [
        "retire-legacy-at-restart",
        "publish-profile",
        "register-open-service",
        "complete-migration",
    ] {
        let mut backend = FakeMigrationBackend {
            fail_at: Some(stage),
            ..FakeMigrationBackend::default()
        };

        let error = migrate_from_legacy_at_restart(&mut backend, b"profile").unwrap_err();

        assert!(error.contains(&format!("{stage} failed")), "{error}");
        assert_eq!(error.rollback, RollbackOutcome::Completed);
        assert_eq!(
            &backend.operations[backend.operations.len() - 2..],
            ["cancel-legacy-retirement", "rollback-open-service"],
            "missing rollback after {stage}"
        );
        assert!(!backend.operations.contains(&"stop-legacy"));
        assert!(!backend.operations.contains(&"restore-legacy"));
        assert!(!backend.open_service_installed);
    }
}

#[test]
fn a_failed_immediate_migration_goes_back_to_waiting_for_the_restart() {
    let mut backend = FakeMigrationBackend {
        fail_at: Some("verify-injection-smoke"),
        restart_pending: true,
        ..FakeMigrationBackend::default()
    };

    let error = migrate_from_legacy(&mut backend, b"profile").unwrap_err();

    assert_eq!(error.rollback, RollbackOutcome::Completed);
    assert_eq!(
        &backend.operations[backend.operations.len() - 3..],
        [
            "rollback-open-service",
            "restore-legacy",
            "retire-restored-legacy",
        ],
        "the restored new service starts at the restart, so the legacy one must not"
    );
}

#[test]
fn an_incomplete_restore_still_keeps_the_legacy_service_from_starting_with_the_new_one() {
    let mut backend = FakeMigrationBackend {
        fail_at: Some("restore-legacy"),
        restart_pending: true,
        verification: MigrationVerification {
            telemetry_verified: false,
            ..MigrationVerification::fully_verified()
        },
        ..FakeMigrationBackend::default()
    };

    let error = migrate_from_legacy(&mut backend, b"profile").unwrap_err();

    assert_eq!(error.rollback, RollbackOutcome::Failed);
    assert_eq!(backend.operations.last(), Some(&"retire-restored-legacy"));
}

#[test]
fn repeating_a_scheduled_migration_never_reenables_the_legacy_start_on_failure() {
    let mut backend = FakeMigrationBackend {
        fail_at: Some("register-open-service"),
        restart_pending: true,
        ..FakeMigrationBackend::default()
    };

    migrate_from_legacy_at_restart(&mut backend, b"profile").unwrap_err();

    assert_eq!(backend.operations.last(), Some(&"rollback-open-service"));
    assert!(!backend.operations.contains(&"cancel-legacy-retirement"));
}

#[test]
fn registration_never_starts_the_new_service() {
    let mut status = absent_status();
    for (installation, drift, expected) in [
        (
            InstallationState::Absent,
            false,
            &[SystemServiceAction::Install][..],
        ),
        (
            InstallationState::Outdated,
            false,
            &[SystemServiceAction::Upgrade][..],
        ),
        (
            InstallationState::Current,
            true,
            &[SystemServiceAction::Repair][..],
        ),
        (InstallationState::Current, false, &[][..]),
    ] {
        status.installation = installation;
        status.configuration_drift = drift;
        assert_eq!(migration_registration_actions(&status), Ok(expected));
    }
    status.installation = InstallationState::Invalid;
    assert!(migration_registration_actions(&status).is_err());
}

#[test]
fn migration_failure_rolls_back_open_service_and_restores_legacy_state() {
    let mut backend = FakeMigrationBackend {
        fail_at: Some("publish-profile"),
        ..FakeMigrationBackend::default()
    };

    let error = migrate_from_legacy(&mut backend, b"profile").unwrap_err();

    assert!(error.contains("publish active profile"));
    assert_eq!(
        backend.operations,
        [
            "prepare-backup",
            "validate-backup",
            "capture-open-service",
            "stop-legacy",
            "publish-profile",
            "rollback-open-service",
            "restore-legacy",
        ]
    );
    assert!(!backend.legacy_stopped);
    assert!(!backend.legacy_removed);
}

#[test]
fn legacy_removal_revalidates_backup_health_digest_and_telemetry() {
    let mut backend = FakeMigrationBackend {
        legacy_stopped: true,
        ..FakeMigrationBackend::default()
    };

    remove_legacy_after_verification(&mut backend, b"profile").unwrap();

    assert_eq!(
        backend.operations,
        ["validate-backup", "verify-removal", "remove-legacy"]
    );
    assert!(backend.legacy_removed);
}

#[test]
fn failed_legacy_removal_leaves_the_legacy_service_stopped_without_restarting_it() {
    // Restarting the legacy service on a removal failure would double-inject
    // against the already-live new service, so removal failure must leave the
    // legacy service stopped and disabled rather than restore (restart) it.
    let mut backend = FakeMigrationBackend {
        fail_at: Some("remove-legacy"),
        legacy_stopped: true,
        ..FakeMigrationBackend::default()
    };

    let error = remove_legacy_after_verification(&mut backend, b"profile").unwrap_err();

    assert!(error.contains("remove legacy service"));
    assert!(error.contains("stopped and disabled"));
    assert_eq!(
        backend.operations,
        ["validate-backup", "verify-removal", "remove-legacy"]
    );
    assert!(
        backend.legacy_stopped,
        "the legacy service must stay stopped, never restarted, on removal failure"
    );
    assert!(!backend.legacy_removed);
}

#[test]
fn failed_first_install_removes_the_new_open_service_residue() {
    let mut backend = FakeMigrationBackend {
        fail_at: Some("verify-ready"),
        ..FakeMigrationBackend::default()
    };

    migrate_from_legacy(&mut backend, b"profile").unwrap_err();

    assert!(!backend.open_service_installed);
    assert_eq!(
        &backend.operations[backend.operations.len() - 2..],
        ["rollback-open-service", "restore-legacy"]
    );
}

#[test]
fn every_mutating_migration_stage_failure_runs_both_rollbacks() {
    for stage in [
        "stop-legacy",
        "publish-profile",
        "activate-open-service",
        "verify-ready",
        "verify-injection-smoke",
        "complete-migration",
    ] {
        let mut backend = FakeMigrationBackend {
            fail_at: Some(stage),
            ..FakeMigrationBackend::default()
        };

        let error = migrate_from_legacy(&mut backend, b"profile").unwrap_err();

        assert!(error.contains("failed"), "missing stage error for {stage}");
        assert_eq!(
            &backend.operations[backend.operations.len() - 2..],
            ["rollback-open-service", "restore-legacy"],
            "missing rollback after {stage}"
        );
    }
}

#[test]
fn false_ready_or_profile_digest_rolls_back_migration() {
    for verification in [
        MigrationVerification {
            scm_running_ready: false,
            ..MigrationVerification::fully_verified()
        },
        MigrationVerification {
            active_digest_match: false,
            ..MigrationVerification::fully_verified()
        },
    ] {
        let mut backend = FakeMigrationBackend {
            verification,
            ..FakeMigrationBackend::default()
        };

        let error = migrate_from_legacy(&mut backend, b"profile").unwrap_err();

        assert!(error.contains("strict Ready or profile digest mismatch"));
        assert_eq!(
            &backend.operations[backend.operations.len() - 2..],
            ["rollback-open-service", "restore-legacy"]
        );
    }
}

#[test]
fn removal_after_a_restart_proves_the_missing_injection_itself() {
    let mut backend = FakeMigrationBackend {
        verification: MigrationVerification {
            telemetry_verified: false,
            ..MigrationVerification::fully_verified()
        },
        smoke_records_injections: true,
        legacy_stopped: true,
        ..FakeMigrationBackend::default()
    };

    remove_legacy_after_verification(&mut backend, b"profile").unwrap();

    assert_eq!(
        backend.operations,
        [
            "validate-backup",
            "verify-removal",
            "verify-injection-smoke",
            "verify-removal",
            "remove-legacy",
        ]
    );
}

#[test]
fn a_failed_injection_smoke_never_permits_legacy_removal() {
    let mut backend = FakeMigrationBackend {
        verification: MigrationVerification {
            telemetry_verified: false,
            ..MigrationVerification::fully_verified()
        },
        legacy_stopped: true,
        ..FakeMigrationBackend::default()
    };

    let error = remove_legacy_after_verification(&mut backend, b"profile").unwrap_err();

    assert!(error.contains("x86/x64 injection smoke"));
    assert_eq!(
        backend.operations,
        [
            "validate-backup",
            "verify-removal",
            "verify-injection-smoke"
        ]
    );
    assert!(!backend.legacy_removed);
}

#[test]
fn invalid_or_reparse_backed_receipt_blocks_removal_before_health_is_read() {
    let mut backend = FakeMigrationBackend {
        backup_valid: false,
        legacy_stopped: true,
        ..FakeMigrationBackend::default()
    };

    let error = remove_legacy_after_verification(&mut backend, b"profile").unwrap_err();

    assert!(error.contains("backup receipt is invalid"));
    assert_eq!(backend.operations, ["validate-backup"]);
    assert!(!backend.legacy_removed);
}

#[test]
fn migration_without_both_architecture_smoke_rolls_back() {
    let mut backend = FakeMigrationBackend {
        verification: MigrationVerification {
            telemetry_verified: false,
            ..MigrationVerification::fully_verified()
        },
        ..FakeMigrationBackend::default()
    };

    let error = migrate_from_legacy(&mut backend, b"profile").unwrap_err();

    assert!(error.contains("x86/x64 injection smoke"));
    assert_eq!(
        &backend.operations[backend.operations.len() - 3..],
        [
            "verify-injection-smoke",
            "rollback-open-service",
            "restore-legacy"
        ]
    );
}
