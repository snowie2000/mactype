use super::action_failure::{ActionFailure, RollbackOutcome};
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct MigrationVerification {
    pub(super) scm_running_ready: bool,
    pub(super) active_digest_match: bool,
    pub(super) telemetry_verified: bool,
}

impl MigrationVerification {
    #[cfg(test)]
    pub(super) const fn fully_verified() -> Self {
        Self {
            scm_running_ready: true,
            active_digest_match: true,
            telemetry_verified: true,
        }
    }

    pub(super) const fn permits_removal(self) -> bool {
        self.scm_running_ready && self.active_digest_match && self.telemetry_verified
    }
}

pub(super) trait MigrationBackend {
    type OpenServiceSnapshot;

    /// Whether an earlier hand-over already waits for a Windows restart.
    fn restart_is_pending(&mut self) -> bool;
    fn prepare_legacy_backup(&mut self) -> Result<(), ActionFailure>;
    fn legacy_backup_is_valid(&mut self) -> bool;
    fn capture_open_service(&mut self) -> Result<Self::OpenServiceSnapshot, String>;
    fn stop_legacy(&mut self) -> Result<(), String>;
    fn retire_legacy_at_restart(&mut self) -> Result<(), String>;
    fn publish_profile(
        &mut self,
        snapshot: &Self::OpenServiceSnapshot,
        profile: &[u8],
    ) -> Result<(), String>;
    fn activate_open_service(&mut self, snapshot: &Self::OpenServiceSnapshot)
    -> Result<(), String>;
    /// Installs the service for the next Windows start and leaves it stopped.
    fn register_open_service(&mut self, snapshot: &Self::OpenServiceSnapshot)
    -> Result<(), String>;
    fn strict_ready(&mut self, expected_digest: &str) -> Result<bool, String>;
    fn verify_injection_smoke(&mut self, expected_digest: &str) -> Result<bool, String>;
    fn complete_migration(&mut self, snapshot: &Self::OpenServiceSnapshot) -> Result<(), String>;
    fn rollback_open_service(
        &mut self,
        snapshot: &Self::OpenServiceSnapshot,
    ) -> Result<(), ActionFailure>;
    fn restore_legacy(&mut self) -> Result<(), String>;
    fn cancel_legacy_retirement(&mut self) -> Result<(), String>;
    fn retire_restored_legacy(&mut self) -> Result<(), String>;
    fn removal_verification(
        &mut self,
        expected_digest: &str,
    ) -> Result<MigrationVerification, String>;
    fn remove_legacy(&mut self) -> Result<(), String>;
}

pub(super) fn migration_activation_actions(
    installation: InstallationState,
) -> Result<&'static [SystemServiceAction], String> {
    match installation {
        InstallationState::Absent => {
            Ok(&[SystemServiceAction::Install, SystemServiceAction::Start])
        }
        InstallationState::Outdated => {
            Ok(&[SystemServiceAction::Upgrade, SystemServiceAction::Start])
        }
        InstallationState::Current => Ok(&[SystemServiceAction::Start]),
        _ => Err("the open service snapshot cannot be activated safely".to_owned()),
    }
}

pub(super) fn migration_registration_actions(
    status: &SystemServiceStatus,
) -> Result<&'static [SystemServiceAction], String> {
    match status.installation {
        InstallationState::Absent => Ok(&[SystemServiceAction::Install]),
        InstallationState::Outdated => Ok(&[SystemServiceAction::Upgrade]),
        InstallationState::Current if status.configuration_drift => {
            Ok(&[SystemServiceAction::Repair])
        }
        InstallationState::Current => Ok(&[]),
        _ => Err("the open service snapshot cannot be registered safely".to_owned()),
    }
}

struct MigrationStart<S> {
    open_service: S,
    restart_was_pending: bool,
}

fn begin_migration<B: MigrationBackend>(
    backend: &mut B,
) -> Result<MigrationStart<B::OpenServiceSnapshot>, ActionFailure> {
    let restart_was_pending = backend.restart_is_pending();
    backend.prepare_legacy_backup().map_err(|failure| {
        if matches!(
            failure.kind,
            super::action_failure::ActionFailureKind::Blocked(_)
        ) {
            failure
        } else {
            ActionFailure::internal_at(
                "prepare legacy backup",
                format!("prepare legacy backup: {failure}"),
            )
        }
    })?;
    if !backend.legacy_backup_is_valid() {
        return Err(ActionFailure::internal_at(
            "validate legacy backup",
            "validate legacy backup: backup receipt is invalid",
        ));
    }
    let open_service = backend.capture_open_service().map_err(|error| {
        ActionFailure::internal_at(
            "capture open service state",
            format!("capture open service state: {error}"),
        )
    })?;
    Ok(MigrationStart {
        open_service,
        restart_was_pending,
    })
}

/// Hands over at the next Windows restart. Stopping the legacy service unloads
/// its module from every running program, and a program still inside that
/// module crashes, so it keeps running until the restart ends all of them.
pub(super) fn migrate_from_legacy_at_restart(
    backend: &mut impl MigrationBackend,
    profile: &[u8],
) -> Result<(), ActionFailure> {
    let start = begin_migration(backend)?;
    let snapshot = &start.open_service;
    let failed = if let Err(error) = backend.retire_legacy_at_restart() {
        Some(("retire legacy service at restart", error))
    } else if let Err(error) = backend.publish_profile(snapshot, profile) {
        Some(("publish active profile", error))
    } else if let Err(error) = backend.register_open_service(snapshot) {
        Some(("register open service", error))
    } else if let Err(error) = backend.complete_migration(snapshot) {
        Some(("complete migration runtime protection", error))
    } else {
        None
    };
    failed.map_or(Ok(()), |(stage, error)| {
        // The start types decide what runs after a restart, so the legacy one
        // is back before anything longer can fail.
        let legacy_rollback = if start.restart_was_pending {
            None
        } else {
            backend.cancel_legacy_retirement().err()
        };
        let open_rollback = backend.rollback_open_service(snapshot).err();
        Err(rolled_back_failure(
            stage,
            error,
            open_rollback,
            legacy_rollback,
        ))
    })
}

pub(super) fn migrate_from_legacy(
    backend: &mut impl MigrationBackend,
    profile: &[u8],
) -> Result<(), ActionFailure> {
    let start = begin_migration(backend)?;
    if let Err(error) = backend.stop_legacy() {
        return Err(rollback_migration_failure(
            backend,
            &start,
            "stop legacy service",
            error,
        ));
    }
    if let Err(error) = backend.publish_profile(&start.open_service, profile) {
        return Err(rollback_migration_failure(
            backend,
            &start,
            "publish active profile",
            error,
        ));
    }
    if let Err(error) = backend.activate_open_service(&start.open_service) {
        return Err(rollback_migration_failure(
            backend,
            &start,
            "activate open service",
            error,
        ));
    }
    let expected = GenerationId::from_profile_bytes(profile);
    match backend.strict_ready(expected.as_str()) {
        Ok(true) => {}
        Ok(false) => {
            return Err(rollback_migration_failure(
                backend,
                &start,
                "verify open service readiness",
                "strict Ready or profile digest mismatch".to_owned(),
            ));
        }
        Err(error) => {
            return Err(rollback_migration_failure(
                backend,
                &start,
                "verify open service readiness",
                error,
            ));
        }
    }
    match backend.verify_injection_smoke(expected.as_str()) {
        Ok(true) => {}
        Ok(false) => {
            return Err(rollback_migration_failure(
                backend,
                &start,
                "verify x86/x64 injection smoke",
                "both fixed-architecture marker processes were not injected".to_owned(),
            ));
        }
        Err(error) => {
            return Err(rollback_migration_failure(
                backend,
                &start,
                "verify x86/x64 injection smoke",
                error,
            ));
        }
    }
    if let Err(error) = backend.complete_migration(&start.open_service) {
        return Err(rollback_migration_failure(
            backend,
            &start,
            "complete migration runtime protection",
            error,
        ));
    }
    Ok(())
}

fn rollback_migration_failure<B: MigrationBackend>(
    backend: &mut B,
    start: &MigrationStart<B::OpenServiceSnapshot>,
    stage: &str,
    primary: String,
) -> ActionFailure {
    let open_rollback = backend.rollback_open_service(&start.open_service).err();
    let legacy_rollback = restore_legacy_state(backend, start.restart_was_pending).err();
    rolled_back_failure(stage, primary, open_rollback, legacy_rollback)
}

/// The restored open service starts at the next restart again, so a legacy
/// service that was waiting for that restart must not start with it.
fn restore_legacy_state(
    backend: &mut impl MigrationBackend,
    restart_was_pending: bool,
) -> Result<(), String> {
    let restored = backend.restore_legacy();
    if !restart_was_pending {
        return restored;
    }
    match (restored, backend.retire_restored_legacy()) {
        (Err(restored), Err(retired)) => Err(format!("{restored}; {retired}")),
        (restored, retired) => restored.and(retired),
    }
}

fn rolled_back_failure(
    stage: &str,
    primary: String,
    open_rollback: Option<ActionFailure>,
    legacy_rollback: Option<String>,
) -> ActionFailure {
    let rollback_failed = open_rollback.is_some() || legacy_rollback.is_some();
    let mut error = format!("{stage}: {primary}");
    if let Some(rollback) = open_rollback {
        error.push_str(&format!("; open service rollback failed: {rollback}"));
    }
    if let Some(rollback) = legacy_rollback {
        error.push_str(&format!("; legacy service restore failed: {rollback}"));
    }
    let rollback = if rollback_failed {
        RollbackOutcome::Failed
    } else {
        RollbackOutcome::Completed
    };
    ActionFailure::internal_at(stage, error).with_rollback(rollback)
}

fn removal_verification(
    backend: &mut impl MigrationBackend,
    expected: &GenerationId,
) -> Result<MigrationVerification, ActionFailure> {
    backend
        .removal_verification(expected.as_str())
        .map_err(|error| {
            ActionFailure::internal_at(
                "verify legacy removal gate",
                format!("verify legacy removal gate: {error}"),
            )
        })
}

pub(super) fn remove_legacy_after_verification(
    backend: &mut impl MigrationBackend,
    profile: &[u8],
) -> Result<(), ActionFailure> {
    if !backend.legacy_backup_is_valid() {
        return Err(ActionFailure::internal_at(
            "validate legacy backup",
            "validate legacy backup: backup receipt is invalid",
        ));
    }
    let expected = GenerationId::from_profile_bytes(profile);
    let mut verification = removal_verification(backend, &expected)?;
    // After a restart nothing has proved an injection yet, and a machine that
    // starts x86 programs only through the relay never records one by itself.
    if verification.scm_running_ready
        && verification.active_digest_match
        && !verification.telemetry_verified
    {
        let smoke = match backend.verify_injection_smoke(expected.as_str()) {
            Ok(true) => Ok(()),
            Ok(false) => {
                Err("both fixed-architecture marker processes were not injected".to_owned())
            }
            Err(error) => Err(error),
        };
        smoke.map_err(|error| {
            ActionFailure::internal_at(
                "verify x86/x64 injection smoke",
                format!("verify x86/x64 injection smoke: {error}"),
            )
        })?;
        verification = removal_verification(backend, &expected)?;
    }
    if !verification.permits_removal() {
        return Err(ActionFailure::internal_at(
            "verify legacy removal gate",
            "verify legacy removal gate: Ready, profile digest, or x86/x64 telemetry is missing",
        ));
    }
    if let Err(error) = backend.remove_legacy() {
        // Do not restore (restart) the legacy service on a removal failure. By the
        // time removal runs, the new service is already the verified live injector,
        // so restarting the legacy service would double-inject. The legacy service
        // is stopped and disabled, so leaving it in place is safe; the caller can
        // retry removal or roll back explicitly.
        return Err(ActionFailure::internal_at(
            "remove legacy service",
            format!(
                "remove legacy service: {error}; the legacy service remains stopped and disabled"
            ),
        )
        .with_rollback(RollbackOutcome::FailClosedLegacyStopped));
    }
    Ok(())
}
