#![forbid(unsafe_code)]

use mactype_service_contract::event_log::{EventArea, EventLogWriter, EventSeverity, EventSource};
use std::{
    collections::BTreeMap,
    sync::atomic::{AtomicBool, Ordering},
};

use crate::{SetupCommand, SetupError};

static WRITE_ERROR_REPORTED: AtomicBool = AtomicBool::new(false);

impl SetupError {
    fn event_stage(&self) -> &'static str {
        match self {
            Self::Io(_) => "machine storage I/O failed",
            Self::MachineOperation { operation, .. } => operation,
            Self::InvalidProfile(_) => "profile validation failed",
            Self::InvalidMetadata => "source metadata is invalid",
            Self::InvalidPointer => "generation pointer is invalid",
            Self::TamperedGeneration => "profile generation hash does not match",
            Self::ReparsePoint(_) => "reparse points are forbidden in machine storage",
            Self::NoPreviousGeneration => "no previous generation is available",
            Self::CleanupUnknown(_) => "machine cleanup state is unknown",
            Self::RollbackFailed { .. } => "machine rollback failed",
            Self::Manifest(_) => "runtime manifest is invalid",
            Self::Runtime(_) => "machine runtime operation failed",
        }
    }
}

pub(crate) fn command_verb(command: SetupCommand) -> &'static str {
    match command {
        SetupCommand::Broker(command) => command.verb(),
        SetupCommand::BootstrapInstall(policy) => policy.verb(),
        SetupCommand::UninstallOwned => "uninstall-owned",
    }
}

pub(crate) fn command_failed(command: SetupCommand, error: &SetupError, profile: Option<&[u8]>) {
    let result = writer().and_then(|writer| command_failed_with(&writer, command, error, profile));
    report_write_error(result);
}

fn command_failed_with(
    writer: &EventLogWriter,
    command: SetupCommand,
    error: &SetupError,
    profile: Option<&[u8]>,
) -> Result<(), String> {
    let text = error.to_string();
    let stage = error.event_stage();
    let profile = profile.map(|bytes| String::from_utf8_lossy(bytes).into_owned());
    writer
        .record(
            EventSource::ServiceSetup,
            EventSeverity::Error,
            EventArea::Setup,
            "setup-command-failed",
            &[("command", command_verb(command)), ("stage", stage)],
            Some(&text),
            profile
                .as_deref()
                .into_iter()
                .collect::<Vec<_>>()
                .as_slice(),
        )
        .map_err(|error| error.to_string())
}

pub(crate) fn rollback_completed(command: &str) {
    write(
        EventSeverity::Notice,
        "setup-rollback-completed",
        BTreeMap::from([("command".to_owned(), command.to_owned())]),
        None,
        &[],
    );
}

pub(crate) fn service_configuration_repaired(fields: &[&str]) {
    write(
        EventSeverity::Notice,
        "service-configuration-repaired",
        BTreeMap::from([("fields".to_owned(), fields.join(","))]),
        None,
        &[],
    );
}

fn write(
    severity: EventSeverity,
    code: &str,
    params: BTreeMap<String, String>,
    detail: Option<String>,
    redactions: &[&str],
) {
    let result = writer().and_then(|writer| {
        let params = params
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
            .collect::<Vec<_>>();
        writer
            .record(
                EventSource::ServiceSetup,
                severity,
                EventArea::Setup,
                code,
                &params,
                detail.as_deref(),
                redactions,
            )
            .map_err(|error| error.to_string())
    });
    report_write_error(result);
}

fn report_write_error(result: Result<(), String>) {
    if let Err(error) = result
        && !WRITE_ERROR_REPORTED.swap(true, Ordering::AcqRel)
    {
        eprintln!(
            "recording the setup event log failed: {}",
            error.replace(['\r', '\n'], " ")
        );
    }
}

fn writer() -> Result<EventLogWriter, String> {
    #[cfg(windows)]
    {
        crate::windows::event_log_path()
            .map(EventLogWriter::new)
            .map_err(|error| error.to_string())
    }
    #[cfg(not(windows))]
    {
        Err("setup event logging requires Windows machine paths".to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mactype_service_contract::{BrokerCommand, event_log::read_events};

    #[test]
    fn recorded_stage_identifies_the_setup_error_without_paths_or_details() {
        use mactype_service_contract::ProfileError;
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("setup.log");
        let writer = EventLogWriter::new(path.clone());
        let cases = [
            (
                SetupError::Io(std::io::Error::other("I/O")),
                "machine storage I/O failed",
            ),
            (
                SetupError::InvalidProfile(ProfileError::InvalidIni),
                "profile validation failed",
            ),
            (SetupError::InvalidMetadata, "source metadata is invalid"),
            (SetupError::InvalidPointer, "generation pointer is invalid"),
            (
                SetupError::TamperedGeneration,
                "profile generation hash does not match",
            ),
            (
                SetupError::ReparsePoint(r"C:\data".into()),
                "reparse points are forbidden in machine storage",
            ),
            (
                SetupError::NoPreviousGeneration,
                "no previous generation is available",
            ),
            (
                SetupError::CleanupUnknown("unknown".into()),
                "machine cleanup state is unknown",
            ),
            (
                SetupError::Manifest("bad".into()),
                "runtime manifest is invalid",
            ),
            (
                SetupError::Runtime("failed".into()),
                "machine runtime operation failed",
            ),
            (
                SetupError::RollbackFailed {
                    operation: "upgrade".into(),
                    restoration: "restart".into(),
                },
                "machine rollback failed",
            ),
            (
                SetupError::InvalidPointer
                    .at_machine_path("activate", std::path::Path::new(r"C:\data")),
                "activate",
            ),
        ];
        for (error, expected) in cases {
            command_failed_with(
                &writer,
                SetupCommand::Broker(BrokerCommand::PublishProfile),
                &error,
                None,
            )
            .unwrap();
            let event = read_events(std::slice::from_ref(&path), 1).pop().unwrap();
            assert_eq!(event.params["stage"], expected, "{error}");
        }
    }

    #[test]
    fn setup_failure_keeps_stage_and_redacts_profile_bytes() {
        let root = std::env::temp_dir().join(format!("setup-event-log-{}", std::process::id()));
        let path = root.join("setup.log");
        let profile = b"[General]\r\nSecret=private";
        let error = SetupError::Runtime(format!(
            "publish profile: rejected {} 00112233445566778899aabbccddeeff",
            String::from_utf8_lossy(profile)
        ));
        command_failed_with(
            &EventLogWriter::new(path.clone()),
            SetupCommand::Broker(BrokerCommand::PublishProfile),
            &error,
            Some(profile),
        )
        .unwrap();
        let event = read_events(std::slice::from_ref(&path), 1).pop().unwrap();
        assert_eq!(event.params["command"], "publish-profile");
        assert_eq!(event.params["stage"], "machine runtime operation failed");
        assert!(
            event
                .detail
                .as_deref()
                .unwrap()
                .contains("[redacted-profile]")
        );
        let disk = std::fs::read_to_string(path).unwrap();
        assert!(!disk.contains("Secret=private"));
        assert!(!disk.contains("00112233445566778899aabbccddeeff"));
        let _ = std::fs::remove_dir_all(root);
    }
}
