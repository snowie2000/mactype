#![cfg(windows)]

use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use mactype_service_contract::HealthReport;
use mactype_service_host::{
    HEALTH_PIPE_SECURITY_SDDL, HealthPublisher, HostEventLogger, NamedPipeHealthPublisher,
};
use mactype_service_platform::{
    NamedPipeClient, NamedPipeServer, OwnedSid, SecurityDescriptor, current_token_is_member_of,
};

const ERROR_ACCESS_DENIED: i32 = 5;
const ERROR_PIPE_BUSY: i32 = 231;
const ERROR_PIPE_NOT_CONNECTED: i32 = 233;

fn read_report(pipe_name: &str) -> std::io::Result<HealthReport> {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut buffer = [0; 1024];
    loop {
        match NamedPipeClient::open_read(pipe_name).and_then(|client| client.read(&mut buffer)) {
            Ok(read) => return Ok(serde_json::from_slice(&buffer[..read]).unwrap()),
            // The server drops a client as soon as its report is written, also
            // one that was scheduled too late to read it.
            Err(error)
                if Instant::now() < deadline
                    && matches!(
                        error.raw_os_error(),
                        Some(ERROR_PIPE_BUSY | ERROR_PIPE_NOT_CONNECTED)
                    ) =>
            {
                thread::sleep(Duration::from_millis(5));
            }
            Err(error) => return Err(error),
        }
    }
}

#[test]
fn precreated_health_pipe_does_not_block_publication() {
    let name = format!(r"\\.\pipe\mactype-health-restart-{}", std::process::id());
    let descriptor = SecurityDescriptor::from_sddl("D:P(A;;GA;;;WD)").unwrap();
    let _foreign = NamedPipeServer::create(&name, &descriptor, 1024).unwrap();
    let backup = format!("{name}-backup");
    let setup = format!("{name}-setup");
    let directory = tempfile::tempdir().unwrap();
    let log = directory.path().join("events.log");
    let events = HostEventLogger::new(log.clone());
    let publisher = NamedPipeHealthPublisher::start([&setup, &name, &backup], &events).unwrap();
    let report = HealthReport::ready("test", Some(format!("sha256:{}", "a".repeat(64))));
    publisher.publish(&report).unwrap();
    assert_eq!(read_report(&backup).unwrap(), report);
    // Only administrators may open the pipe setup reads, so no other client can
    // keep it busy.
    let administrators = OwnedSid::from_string("S-1-5-32-544").unwrap();
    match read_report(&setup) {
        Ok(read) => {
            assert!(current_token_is_member_of(&administrators));
            assert_eq!(read, report);
        }
        Err(error) => {
            assert!(!current_token_is_member_of(&administrators));
            assert_eq!(error.raw_os_error(), Some(ERROR_ACCESS_DENIED));
        }
    }
    let events = std::fs::read_to_string(log).unwrap();
    assert_eq!(events.matches("service-health-pipe-fallback").count(), 1);
}

#[test]
fn a_client_that_leaves_before_it_is_served_frees_the_health_pipe() {
    let name = format!(r"\\.\pipe\mactype-health-abandoned-{}", std::process::id());
    let [setup, fallback] = ["setup", "fallback"].map(|label| format!("{name}-{label}"));
    let directory = tempfile::tempdir().unwrap();
    let events = HostEventLogger::new(directory.path().join("events.log"));
    let publisher = NamedPipeHealthPublisher::start([&setup, &name, &fallback], &events).unwrap();
    let report = HealthReport::ready("test", Some(format!("sha256:{}", "a".repeat(64))));
    publisher.publish(&report).unwrap();

    drop(NamedPipeClient::open_read(&name).unwrap());

    assert_eq!(read_report(&name).unwrap(), report);
}

#[test]
fn health_pipe_acl_is_explicit_read_only_for_authenticated_users() {
    assert_eq!(
        HEALTH_PIPE_SECURITY_SDDL,
        "D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GR;;;AU)"
    );
    assert!(HEALTH_PIPE_SECURITY_SDDL.contains("(A;;GA;;;SY)"));
    assert!(HEALTH_PIPE_SECURITY_SDDL.contains("(A;;GA;;;BA)"));
    assert!(HEALTH_PIPE_SECURITY_SDDL.contains("(A;;GR;;;AU)"));
    assert!(!HEALTH_PIPE_SECURITY_SDDL.contains("(A;;GW;;;AU)"));
    assert!(!HEALTH_PIPE_SECURITY_SDDL.contains("(A;;GA;;;AU)"));
}

#[test]
fn stalled_health_client_cannot_block_service_shutdown() {
    let pipe_name = format!(
        r"\\.\pipe\MacTypeControlCenter.health.shutdown-test.{}",
        std::process::id()
    );
    let directory = tempfile::tempdir().unwrap();
    let events = HostEventLogger::new(directory.path().join("events.log"));
    let [setup, fallback] = ["setup", "fallback"].map(|label| format!("{pipe_name}.{label}"));
    let publisher =
        NamedPipeHealthPublisher::start([&setup, &pipe_name, &fallback], &events).unwrap();
    publisher
        .publish(&HealthReport::ready(
            "test",
            Some(
                "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                    .to_owned(),
            ),
        ))
        .unwrap();

    // A client that connects and never reads: the server must not wait on it.
    let client = NamedPipeClient::open_read(&pipe_name).unwrap();
    thread::sleep(Duration::from_millis(250));

    let (finished_tx, finished_rx) = mpsc::channel();
    let started = Instant::now();
    let drop_worker = thread::spawn(move || {
        drop(publisher);
        let _ = finished_tx.send(());
    });
    let bounded = finished_rx.recv_timeout(Duration::from_secs(1)).is_ok();
    drop(client);
    drop_worker.join().unwrap();

    assert!(bounded, "stalled health client blocked publisher shutdown");
    assert!(started.elapsed() < Duration::from_secs(2));
}
