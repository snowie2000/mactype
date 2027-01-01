use super::*;
use crate::machine_integration::{legacy_mactray, legacy_migration};

fn restart_is_pending() -> bool {
    legacy_waits_for_restart(&legacy_mactray::status(false), &query())
}

fn resume_legacy() -> Result<(), ActionFailure> {
    legacy_migration::cancel_retirement_at_restart().map_err(resume_failure)
}

/// Removes the new service. While a restart is pending that abandons the
/// hand-over, so the legacy service has to start again after it.
pub(in crate::machine_integration::open_service) fn remove_open_service(
    remove: impl FnOnce() -> Result<(), ActionFailure>,
) -> Result<(), ActionFailure> {
    let legacy = legacy_mactray::status(false);
    if legacy.presence == legacy_mactray::ServicePresence::Inaccessible {
        return Err(ActionFailure::internal_at(
            "observe legacy service",
            "the legacy service cannot be queried, so removing the new one could leave neither starting with Windows",
        ));
    }
    let restart_was_pending =
        legacy.state == legacy_mactray::ServiceRuntimeState::Running && legacy.start_disabled;
    let removed = remove();
    if !restart_was_pending || (removed.is_err() && !open_service_goes_away()) {
        return removed;
    }
    match (removed, resume_legacy()) {
        (Err(removed), Err(resumed)) => Err(removed.append_detail(format!("; {resumed}"))),
        (removed, resumed) => removed.and(resumed),
    }
}

/// Whether the new service will not exist after a restart. A program that holds
/// it open, such as the Services console, keeps a deleted service visible, and
/// only a configuration change tells it from an installed one.
fn open_service_goes_away() -> bool {
    use mactype_service_platform::{ServiceAccess, ServiceControlManager, ServiceManagerAccess};
    use windows_sys::Win32::{
        Foundation::ERROR_SERVICE_MARKED_FOR_DELETE, System::Services::SERVICE_AUTO_START,
    };

    let status = query();
    if matches!(
        status.installation,
        InstallationState::Absent | InstallationState::DeletePending
    ) {
        return true;
    }
    if status.backend != ServiceBackend::OpenSource {
        return false;
    }
    let changed = ServiceControlManager::connect(ServiceManagerAccess::Connect)
        .and_then(|manager| {
            manager.open(
                mactype_service_contract::effective_service_name(),
                ServiceAccess::ChangeStartType,
            )
        })
        .and_then(|service| match service {
            Some(service) => service.set_start_type(SERVICE_AUTO_START).map(|()| true),
            None => Ok(false),
        });
    match changed {
        Ok(exists) => !exists,
        Err(error) => error.raw_os_error() == Some(ERROR_SERVICE_MARKED_FOR_DELETE as i32),
    }
}

/// Lets the legacy service start again when a broker died after disabling its
/// start and before registering the service that takes over.
pub(in crate::machine_integration::open_service) fn resume_legacy_without_successor()
-> Result<(), ActionFailure> {
    let legacy = legacy_mactray::status(false);
    if legacy.state != legacy_mactray::ServiceRuntimeState::Running
        || !legacy.start_disabled
        || !legacy_migration::retirement_is_prepared().map_err(resume_failure)?
        || !open_service_goes_away()
    {
        return Ok(());
    }
    resume_legacy()
}

fn resume_failure(error: String) -> ActionFailure {
    ActionFailure::internal_at(
        "restore legacy automatic start",
        format!("the legacy service will not start after a restart: {error}"),
    )
}

#[derive(Default)]
pub(in crate::machine_integration::open_service) struct SystemMigrationBackend {
    removal_digest: Option<String>,
    published_profile: Option<Vec<u8>>,
}

impl MigrationBackend for SystemMigrationBackend {
    type OpenServiceSnapshot = SystemOpenServiceSnapshot;

    fn restart_is_pending(&mut self) -> bool {
        restart_is_pending()
    }

    fn prepare_legacy_backup(&mut self) -> Result<(), ActionFailure> {
        legacy_migration::prepare_backup().map(|_| ())
    }

    fn legacy_backup_is_valid(&mut self) -> bool {
        legacy_migration::backup_is_valid()
    }

    fn capture_open_service(&mut self) -> Result<Self::OpenServiceSnapshot, String> {
        capture_open_service_snapshot()
    }

    fn stop_legacy(&mut self) -> Result<(), String> {
        legacy_migration::stop_legacy().map(|_| ())
    }

    fn retire_legacy_at_restart(&mut self) -> Result<(), String> {
        legacy_migration::retire_legacy_at_restart()
    }

    fn publish_profile(
        &mut self,
        snapshot: &Self::OpenServiceSnapshot,
        profile: &[u8],
    ) -> Result<(), String> {
        ensure_open_service_unchanged(snapshot)?;
        self.published_profile = Some(profile.to_vec());
        let operation = (|| {
            let state = query();
            if state.runtime == RuntimeState::Running {
                run_setup(SystemServiceAction::Stop, None)?;
            }
            run_setup(SystemServiceAction::PublishProfile, Some(profile))
        })();
        combine_mutation_recording(operation, record_protected_mutations(snapshot, profile))
    }

    fn activate_open_service(
        &mut self,
        snapshot: &Self::OpenServiceSnapshot,
    ) -> Result<(), String> {
        ensure_open_service_unchanged(snapshot)?;
        let profile = self
            .published_profile
            .as_deref()
            .ok_or_else(|| "migration activation has no published profile receipt".to_owned())?;
        let operation = (|| {
            for action in migration_activation_actions(snapshot.status.installation)? {
                run_setup(*action, None)?;
            }
            Ok(())
        })();
        combine_mutation_recording(operation, record_protected_mutations(snapshot, profile))
    }

    fn register_open_service(
        &mut self,
        snapshot: &Self::OpenServiceSnapshot,
    ) -> Result<(), String> {
        ensure_open_service_unchanged(snapshot)?;
        let profile = self
            .published_profile
            .as_deref()
            .ok_or_else(|| "migration registration has no published profile receipt".to_owned())?;
        let operation = (|| {
            for action in migration_registration_actions(&snapshot.status)? {
                run_setup(*action, None)?;
            }
            // Nothing starts the service here to prove it can, so check what the
            // host refuses to start without: the profile beside its module.
            let runtime = active_runtime_root(&fixed_machine_paths()?)?
                .ok_or_else(|| "the registered runtime is unavailable".to_owned())?;
            if read_bounded_regular_file(
                &runtime.join("MacType.ini"),
                MAX_PROFILE_BYTES as u64,
                "registered runtime profile",
            )? != profile
            {
                return Err("the registered runtime carries a different profile".to_owned());
            }
            let registered = query();
            if registered.installation == InstallationState::Current
                && !registered.configuration_drift
                && registered.runtime == RuntimeState::Stopped
            {
                Ok(())
            } else {
                Err(format!(
                    "the open service is not registered for the next start: installation={:?}, runtime={:?}, drift={}",
                    registered.installation, registered.runtime, registered.configuration_drift
                ))
            }
        })();
        combine_mutation_recording(operation, record_protected_mutations(snapshot, profile))
    }

    fn strict_ready(&mut self, expected_digest: &str) -> Result<bool, String> {
        wait_for_strict_ready_with(expected_digest, 200, query, || {
            std::thread::sleep(std::time::Duration::from_millis(50))
        })
    }

    fn verify_injection_smoke(&mut self, expected_digest: &str) -> Result<bool, String> {
        system_injection_smoke(expected_digest)
    }

    fn complete_migration(&mut self, snapshot: &Self::OpenServiceSnapshot) -> Result<(), String> {
        release_migration_runtime_pin(snapshot)
    }

    fn rollback_open_service(
        &mut self,
        snapshot: &Self::OpenServiceSnapshot,
    ) -> Result<(), ActionFailure> {
        rollback_open_service_snapshot(snapshot)
    }

    fn restore_legacy(&mut self) -> Result<(), String> {
        legacy_migration::rollback().map(|_| ())
    }

    fn cancel_legacy_retirement(&mut self) -> Result<(), String> {
        legacy_migration::cancel_retirement_at_restart()
    }

    fn retire_restored_legacy(&mut self) -> Result<(), String> {
        legacy_migration::retire_restored_legacy_at_restart()
    }

    fn removal_verification(
        &mut self,
        expected_digest: &str,
    ) -> Result<MigrationVerification, String> {
        let verification = system_removal_verification(expected_digest)?;
        self.removal_digest = verification
            .permits_removal()
            .then(|| expected_digest.to_owned());
        Ok(verification)
    }

    fn remove_legacy(&mut self) -> Result<(), String> {
        let expected = self
            .removal_digest
            .as_deref()
            .ok_or_else(|| "legacy removal has no verified profile digest".to_owned())?;
        let verification = system_removal_verification(expected)?;
        if !verification.permits_removal() {
            return Err("legacy removal verification changed before SCM deletion".to_owned());
        }
        legacy_migration::remove_after_verified(legacy_migration::RemovalVerification {
            new_service_ready: verification.scm_running_ready,
            active_digest_match: verification.active_digest_match,
            backup_valid: legacy_migration::backup_is_valid(),
        })
        .map(|_| ())
    }
}

fn wait_for_strict_ready_with(
    expected_digest: &str,
    maximum_attempts: usize,
    mut observe: impl FnMut() -> SystemServiceStatus,
    mut wait: impl FnMut(),
) -> Result<bool, String> {
    if maximum_attempts == 0 {
        return Err("strict Ready verification has no polling budget".to_owned());
    }
    let mut last = None;
    for attempt in 0..maximum_attempts {
        let status = observe();
        if status.system_injection_active(Some(expected_digest)) {
            return Ok(true);
        }
        last = Some(status);
        if attempt + 1 < maximum_attempts {
            wait();
        }
    }
    let status = last.expect("at least one strict Ready observation");
    Err(format!(
        "strict Ready timed out: backend={:?}, installation={:?}, runtime={:?}, health={:?}, activeProfileDigest={}, expectedProfileDigest={expected_digest}, win32Error={}",
        status.backend,
        status.installation,
        status.runtime,
        status.health,
        status.active_profile_digest.as_deref().unwrap_or("missing"),
        status
            .win32_error
            .map_or_else(|| "none".to_owned(), |error| error.to_string())
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn running_ready(digest: Option<&str>) -> SystemServiceStatus {
        SystemServiceStatus {
            backend: ServiceBackend::OpenSource,
            installation: InstallationState::Current,
            runtime: RuntimeState::Running,
            health: HealthState::Ready,
            binary_path: Some("protected-service.exe".to_owned()),
            win32_error: None,
            active_profile_digest: digest.map(str::to_owned),
            configuration_drift: false,
            can_install: false,
            can_remove: true,
            can_start: false,
            can_stop: true,
            can_repair: false,
            can_upgrade: false,
        }
    }

    #[test]
    fn strict_ready_waits_for_the_live_health_digest_after_persisted_ready() {
        let expected = "sha256:expected";
        let mut observations =
            std::collections::VecDeque::from([running_ready(None), running_ready(Some(expected))]);
        let mut sleeps = 0;

        let result = wait_for_strict_ready_with(
            expected,
            3,
            || observations.pop_front().unwrap(),
            || sleeps += 1,
        );

        assert_eq!(result, Ok(true));
        assert_eq!(sleeps, 1);
    }

    #[test]
    fn strict_ready_timeout_reports_the_observed_status_without_the_profile() {
        let error = wait_for_strict_ready_with("sha256:expected", 2, || running_ready(None), || {})
            .unwrap_err();

        assert!(error.contains("runtime=Running"), "{error}");
        assert!(error.contains("health=Ready"), "{error}");
        assert!(error.contains("activeProfileDigest=missing"), "{error}");
        assert!(!error.contains("[General]"), "{error}");
    }
}
