use std::thread;
use std::time::{Duration, Instant};

use mactype_service_contract::{HealthReport, HealthState};
use mactype_service_platform::NamedPipeClient;

use crate::SetupError;

const POLL_INTERVAL: Duration = Duration::from_millis(100);

fn health_report_matches_expected_profile(
    report: &HealthReport,
    expected_profile_digest: Option<&str>,
) -> bool {
    match expected_profile_digest {
        Some(expected) => report.is_active_for(expected),
        None => report.validate().is_ok() && report.health == HealthState::Ready,
    }
}

pub(super) fn wait_for_ready_health(
    pipes: &[&str],
    expected_service_pid: u32,
    expected_profile_digest: Option<&str>,
    timeout: Duration,
) -> Result<(), SetupError> {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        // The pipe is absent until the service publishes it; every open
        // failure is a reason to keep polling rather than an error.
        if let Ok(client) = NamedPipeClient::open_read_from_process(pipes, expected_service_pid) {
            let mut buffer = vec![0u8; 16 * 1024];
            let read = client.read(&mut buffer).unwrap_or(0);
            drop(client);
            if read > 0 {
                buffer.truncate(read);
                if let Ok(report) = serde_json::from_slice::<HealthReport>(&buffer) {
                    if health_report_matches_expected_profile(&report, expected_profile_digest) {
                        return Ok(());
                    }
                    if report.validate().is_ok() && report.health == HealthState::Ready {
                        return Err(SetupError::Runtime(
                            "service Ready health reported a different active profile digest"
                                .to_owned(),
                        ));
                    }
                    if report.health == HealthState::Failed {
                        return Err(SetupError::Runtime(
                            "service reported failed health during start".to_owned(),
                        ));
                    }
                }
            }
        }
        thread::sleep(POLL_INTERVAL);
    }
    Err(SetupError::Runtime(
        "service did not publish Ready health before timeout".to_owned(),
    ))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use mactype_service_contract::HealthReport;
    use mactype_service_host::{HealthPublisher, HostEventLogger, NamedPipeHealthPublisher};
    use mactype_service_platform::{
        ConnectOutcome, NamedPipeClient, NamedPipeServer, SecurityDescriptor,
    };
    use windows_sys::Win32::Foundation::ERROR_PIPE_NOT_CONNECTED;

    use super::{health_report_matches_expected_profile, wait_for_ready_health};

    #[test]
    fn setup_reads_ready_health_while_clients_keep_the_public_pipes_busy() {
        let pid = std::process::id();
        let [setup, public, fallback, unused] = ["setup", "public", "fallback", "unused"]
            .map(|label| format!(r"\\.\pipe\mactype-setup-health-busy-{pid}-{label}"));
        // A client that reconnects in a loop takes every free moment of a
        // single-instance pipe; one that is never released is the limit of that.
        let descriptor = SecurityDescriptor::from_sddl("D:P(A;;GA;;;WD)").unwrap();
        let _busy = [&public, &fallback].map(|name| {
            let server = NamedPipeServer::create(name, &descriptor, 1024).unwrap();
            (server, NamedPipeClient::open_read(name).unwrap())
        });
        let directory = tempfile::tempdir().unwrap();
        let events = HostEventLogger::new(directory.path().join("events.log"));
        // The publisher's own setup pipe refuses a test run without
        // administrator rights, so its next pipe takes that place here.
        let publisher =
            NamedPipeHealthPublisher::start([&unused, &setup, &unused], &events).unwrap();
        let digest = format!("sha256:{}", "a".repeat(64));
        publisher
            .publish(&HealthReport::ready("0.2.0", Some(digest)))
            .unwrap();

        let timeout = Duration::from_secs(5);
        wait_for_ready_health(&[&setup, &public, &fallback], pid, None, timeout).unwrap();
    }

    #[test]
    fn a_pipe_the_service_already_dropped_is_polled_again() {
        let name = format!(r"\\.\pipe\mactype-setup-health-drop-{}", std::process::id());
        let descriptor = SecurityDescriptor::from_sddl("D:P(A;;GA;;;WD)").unwrap();
        let server = NamedPipeServer::create(&name, &descriptor, 1024).unwrap();
        let client = NamedPipeClient::open_read(&name).unwrap();
        assert_eq!(server.connect().unwrap(), ConnectOutcome::Connected);
        server.write_message(b"report").unwrap();
        server.disconnect();

        let error = client.server_process_id().unwrap_err();
        assert_eq!(error.raw_os_error(), Some(ERROR_PIPE_NOT_CONNECTED as i32));
    }

    #[test]
    fn ready_health_is_accepted_only_from_the_verified_service_process() {
        let pid = std::process::id();
        let primary = format!(r"\\.\pipe\mactype-health-primary-{pid}");
        let backup = format!(r"\\.\pipe\mactype-health-backup-{pid}");
        let descriptor = SecurityDescriptor::from_sddl("D:P(A;;GA;;;WD)").unwrap();
        let pipes = [primary.as_str(), backup.as_str()];
        for expected in [0, pid + 1, pid] {
            let _backup = NamedPipeServer::create(&backup, &descriptor, 1024).unwrap();
            let client = NamedPipeClient::open_read_from_process(&pipes, expected);
            assert_eq!(client.is_ok(), expected == pid);
        }
    }

    #[test]
    fn bootstrap_ready_health_must_match_the_exact_published_profile_digest() {
        let expected = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let wrong = "sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

        assert!(health_report_matches_expected_profile(
            &HealthReport::ready("0.2.0", Some(expected.to_owned())),
            Some(expected),
        ));
        assert!(!health_report_matches_expected_profile(
            &HealthReport::ready("0.2.0", Some(wrong.to_owned())),
            Some(expected),
        ));
    }
}
