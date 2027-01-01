use crate::machine_integration::{legacy_mactray, legacy_migration};
use crate::service_contract::{InstallationState, SystemServiceStatus};
use serde::Serialize;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LegacyMacTrayStatus {
    pub presence: legacy_mactray::ServicePresence,
    pub state: legacy_mactray::ServiceRuntimeState,
    pub binary_path: Option<String>,
    pub win32_error: Option<u32>,
    pub trusted_binary_available: bool,
    pub registry_conflict: bool,
    pub can_remove: bool,
    pub can_stop: bool,
    pub migration_available: bool,
    pub migration_backup_available: bool,
    pub blocks_activation: bool,
    /// The legacy service still runs but no longer starts, and the new service
    /// is installed: a Windows restart completes the hand-over.
    pub restart_pending: bool,
}

/// Whether the next Windows restart hands over from the legacy service. A
/// registered new service counts in any version: it starts at that restart,
/// so the legacy one must not start with it.
pub(super) fn legacy_waits_for_restart(
    legacy: &legacy_mactray::LegacyServiceStatus,
    new_service: &SystemServiceStatus,
) -> bool {
    matches!(
        legacy.presence,
        legacy_mactray::ServicePresence::Owned
            | legacy_mactray::ServicePresence::CompatibleUnquoted
    ) && legacy.state == legacy_mactray::ServiceRuntimeState::Running
        && legacy.start_disabled
        && matches!(
            new_service.installation,
            InstallationState::Current | InstallationState::Outdated
        )
}

pub(super) fn legacy_migration_available(status: &legacy_mactray::LegacyServiceStatus) -> bool {
    let owned = matches!(
        status.presence,
        legacy_mactray::ServicePresence::Owned
            | legacy_mactray::ServicePresence::CompatibleUnquoted
    );
    owned
        && !status.registry_conflict
        && match status.state {
            legacy_mactray::ServiceRuntimeState::Stopped => true,
            legacy_mactray::ServiceRuntimeState::Running => status.trusted_binary_available,
            _ => false,
        }
}

pub(crate) fn legacy_status(
    registry_conflict: bool,
    system_service_active: bool,
    blocks_activation: bool,
    new_service: &SystemServiceStatus,
) -> Option<LegacyMacTrayStatus> {
    let status = legacy_mactray::status(registry_conflict);
    if status.presence == legacy_mactray::ServicePresence::Absent {
        return None;
    }
    let owned = matches!(
        status.presence,
        legacy_mactray::ServicePresence::Owned
            | legacy_mactray::ServicePresence::CompatibleUnquoted
    );
    let backup_available = legacy_migration::backup_is_valid();
    let migration_available = blocks_activation && legacy_migration_available(&status);
    let restart_pending =
        legacy_waits_for_restart(&status, new_service) && !new_service.configuration_drift;
    Some(LegacyMacTrayStatus {
        presence: status.presence,
        state: status.state,
        binary_path: status.binary_path,
        win32_error: status.win32_error,
        trusted_binary_available: status.trusted_binary_available,
        registry_conflict: status.registry_conflict,
        // Removal also requires the legacy service currently Stopped: the backend
        // deletes only a stopped service, so a resumed/auto-restarted legacy must
        // not offer an enabled "Remove" the command would reject. The command
        // proves an x86 and an x64 injection itself before it deletes anything.
        can_remove: owned
            && matches!(status.state, legacy_mactray::ServiceRuntimeState::Stopped)
            && backup_available
            && system_service_active,
        can_stop: status.can_stop,
        migration_available,
        migration_backup_available: backup_available,
        blocks_activation,
        restart_pending,
    })
}
