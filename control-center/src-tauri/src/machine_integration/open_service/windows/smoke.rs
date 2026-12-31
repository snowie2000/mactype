use super::*;

pub(in crate::machine_integration::open_service) fn system_removal_verification(
    expected_digest: &str,
) -> Result<MigrationVerification, String> {
    let status = query();
    let scm_running_ready = status.backend == ServiceBackend::OpenSource
        && status.installation == InstallationState::Current
        && status.runtime == RuntimeState::Running
        && status.health == HealthState::Ready;
    let active_digest_match = status.active_profile_digest.as_deref() == Some(expected_digest);
    if !scm_running_ready || !active_digest_match {
        return Ok(MigrationVerification {
            scm_running_ready,
            active_digest_match,
            telemetry_verified: false,
        });
    }
    let report = read_health_for_scm_process(running_service_process_id()?)?;
    let runtime_generation_id = protected_runtime_generation_id()?;
    Ok(MigrationVerification {
        scm_running_ready,
        active_digest_match,
        telemetry_verified: report.verified_for_migration(&runtime_generation_id, expected_digest),
    })
}

fn protected_runtime_generation_id() -> Result<String, String> {
    let paths = fixed_machine_paths()?;
    let root = active_runtime_root(&paths)?
        .ok_or_else(|| "the protected active runtime is unavailable".to_owned())?;
    runtime_generation_id_from_root(&root)
}

fn runtime_generation_id_from_root(root: &Path) -> Result<String, String> {
    let mut files = BTreeMap::new();
    for name in IMMUTABLE_RUNTIME_FILES {
        let path = root.join(name);
        let bytes = read_bounded_regular_file(
            &path,
            MAX_RUNTIME_FILE_BYTES as u64,
            "protected runtime component",
        )?;
        files.insert(name.to_owned(), bytes);
    }
    runtime_generation_id(&files).map_err(|error| error.to_string())
}

struct MarkerProcess {
    child: Child,
    architecture: InjectionArchitecture,
}

impl MarkerProcess {
    /// Detached, because the runtime's child relay leaves detached children to
    /// the service. A relayed marker already holds the runtime when the service
    /// reaches it and is skipped, which records no injection.
    fn start(architecture: InjectionArchitecture, executable: &Path) -> Result<Self, String> {
        let child = Command::new(executable)
            .args(["-n", "90", "-w", "1000", "127.0.0.1"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(DETACHED_PROCESS)
            .spawn()
            .map_err(|error| error.to_string())?;
        Ok(Self {
            child,
            architecture,
        })
    }

    fn target(&self) -> Result<InjectedTarget, String> {
        let creation_time = Process::from_child(&self.child)
            .and_then(|process| process.creation_time())
            .map_err(|error| format!("could not identify the migration marker: {error}"))?;
        Ok(InjectedTarget {
            pid: self.child.id(),
            creation_time,
        })
    }

    fn exited(&mut self) -> Result<bool, String> {
        self.child
            .try_wait()
            .map(|status| status.is_some())
            .map_err(|error| error.to_string())
    }
}

impl Drop for MarkerProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub(super) fn system_injection_smoke(expected_digest: &str) -> Result<bool, String> {
    // Both markers start before anything else here: once the service reaches
    // this very process in its backlog, a relay may claim later children.
    let mut markers = fixed_marker_executables()?
        .into_iter()
        .map(|(architecture, executable)| MarkerProcess::start(architecture, &executable))
        .collect::<Result<Vec<_>, _>>()?;
    let expected = markers
        .iter()
        .map(|marker| Ok((marker.architecture, marker.target()?)))
        .collect::<Result<Vec<_>, String>>()?;
    let runtime_generation_id = protected_runtime_generation_id()?;
    let service_process_id = running_service_process_id()?;
    let deadline = Instant::now() + MARKER_TIMEOUT;
    if !wait_for_marker_injections(
        expected,
        |architecture, target| {
            read_health_for_scm_process(service_process_id).is_ok_and(|report| {
                report.injection.injected(
                    architecture,
                    target,
                    &runtime_generation_id,
                    expected_digest,
                )
            })
        },
        || {
            for marker in &mut markers {
                if marker.exited()? {
                    return Err("the fixed migration marker exited before injection".to_owned());
                }
            }
            thread::sleep(MARKER_POLL);
            Ok(Instant::now() < deadline)
        },
    )? {
        return Ok(false);
    }
    read_verified_health_with(
        40,
        || read_health_for_scm_process(service_process_id),
        || thread::sleep(Duration::from_millis(25)),
        |report| report.verified_for_migration(&runtime_generation_id, expected_digest),
    )
}

fn read_verified_health_with(
    maximum_attempts: usize,
    mut read: impl FnMut() -> Result<HealthReport, String>,
    mut wait: impl FnMut(),
    verify: impl Fn(&HealthReport) -> bool,
) -> Result<bool, String> {
    if maximum_attempts == 0 {
        return Err("final injection smoke has no health-read retry budget".to_owned());
    }
    let mut last_transport_error = None;
    for attempt in 0..maximum_attempts {
        match read() {
            Ok(report) => return Ok(verify(&report)),
            Err(error) => last_transport_error = Some(error),
        }
        if attempt + 1 < maximum_attempts {
            wait();
        }
    }
    Err(format!(
        "final injection smoke could not read bounded live health after {maximum_attempts} attempts: {}",
        last_transport_error.unwrap_or_else(|| "unknown transport failure".to_owned())
    ))
}

fn fixed_marker_executables() -> Result<[(InjectionArchitecture, PathBuf); 2], String> {
    let machine = Process::open(std::process::id(), ProcessAccess::QueryLimited)
        .and_then(|process| process.machine())
        .map_err(|error| {
            format!("could not determine the native architecture for migration smoke: {error}")
        })?;
    let process_machine = match machine.process {
        MachineKind::I386 => IMAGE_FILE_MACHINE_I386,
        MachineKind::Amd64 => IMAGE_FILE_MACHINE_AMD64,
        MachineKind::Unknown => IMAGE_FILE_MACHINE_UNKNOWN,
        MachineKind::Other(value) => value,
    };
    let native_machine = match machine.native {
        MachineKind::I386 => IMAGE_FILE_MACHINE_I386,
        MachineKind::Amd64 => IMAGE_FILE_MACHINE_AMD64,
        MachineKind::Unknown => IMAGE_FILE_MACHINE_UNKNOWN,
        MachineKind::Other(value) => value,
    };
    let windows = known_folder(KnownFolder::Windows)?;
    let x64_system = windows.join(marker_x64_system_directory(
        process_machine,
        native_machine,
    )?);
    let executables = [
        (
            InjectionArchitecture::X86,
            windows.join("SysWOW64").join("ping.exe"),
        ),
        (InjectionArchitecture::X64, x64_system.join("ping.exe")),
    ];
    for (_, executable) in &executables {
        if !executable.is_file() {
            return Err(format!(
                "the fixed migration marker is unavailable: {}",
                executable.display()
            ));
        }
    }
    Ok(executables)
}

pub(in crate::machine_integration::open_service) fn marker_x64_system_directory(
    process_machine: u16,
    native_machine: u16,
) -> Result<&'static str, String> {
    if native_machine == IMAGE_FILE_MACHINE_ARM64 {
        return Err("native ARM64 cannot run the required x86 and x64 migration smoke".to_owned());
    }
    if native_machine != IMAGE_FILE_MACHINE_AMD64 {
        return Err(
            "migration smoke requires native AMD64 with both x86 and x64 support".to_owned(),
        );
    }
    match process_machine {
        IMAGE_FILE_MACHINE_I386 => Ok("Sysnative"),
        IMAGE_FILE_MACHINE_UNKNOWN | IMAGE_FILE_MACHINE_AMD64 => Ok("System32"),
        _ => Err("the Control Center process architecture is unsupported".to_owned()),
    }
}

/// The service serves one target at a time and lets a stuck helper run to its
/// 20-second bound, so a marker queued behind one is injected only after that.
const MARKER_TIMEOUT: Duration = Duration::from_secs(60);
const MARKER_POLL: Duration = Duration::from_millis(100);

fn wait_for_marker_injections(
    mut pending: Vec<(InjectionArchitecture, InjectedTarget)>,
    mut injected: impl FnMut(InjectionArchitecture, InjectedTarget) -> bool,
    mut keep_waiting: impl FnMut() -> Result<bool, String>,
) -> Result<bool, String> {
    loop {
        pending.retain(|(architecture, target)| !injected(*architecture, *target));
        if pending.is_empty() {
            return Ok(true);
        }
        if !keep_waiting()? {
            return Ok(false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn final_smoke_retries_only_transport_errors_and_accepts_verified_health() {
        let mut observations = VecDeque::from([
            Err("all pipe instances are busy (os error 231)".to_owned()),
            Err("all pipe instances are busy (os error 231)".to_owned()),
            Ok(HealthReport::ready(
                "0.2.0",
                Some("sha256:expected".to_owned()),
            )),
        ]);
        let mut waits = 0;

        let verified = read_verified_health_with(
            4,
            || observations.pop_front().unwrap(),
            || waits += 1,
            |report| report.active_profile_digest.as_deref() == Some("sha256:expected"),
        )
        .unwrap();

        assert!(verified);
        assert_eq!(waits, 2);
    }

    #[test]
    fn final_smoke_fails_closed_without_retrying_a_mismatched_report() {
        let mut observations = VecDeque::from([
            Ok(HealthReport::ready(
                "0.2.0",
                Some("sha256:wrong".to_owned()),
            )),
            Ok(HealthReport::ready(
                "0.2.0",
                Some("sha256:expected".to_owned()),
            )),
        ]);
        let mut waits = 0;

        let verified = read_verified_health_with(
            3,
            || observations.pop_front().unwrap(),
            || waits += 1,
            |report| report.active_profile_digest.as_deref() == Some("sha256:expected"),
        )
        .unwrap();

        assert!(!verified);
        assert_eq!(waits, 0);
        assert_eq!(observations.len(), 1);
    }

    fn marker(pid: u32) -> InjectedTarget {
        InjectedTarget {
            pid,
            creation_time: u64::from(pid) + 1_000,
        }
    }

    #[test]
    fn smoke_finds_markers_the_service_has_already_moved_past() {
        const GENERATION: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        const DIGEST: &str =
            "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let mut telemetry = mactype_service_contract::InjectionTelemetry::default();
        for architecture in [InjectionArchitecture::X86, InjectionArchitecture::X64] {
            for pid in 1..=30 {
                telemetry.record_success(
                    architecture,
                    mactype_service_contract::InjectionSuccess {
                        pid,
                        creation_time: marker(pid).creation_time,
                        session_id: 1,
                        runtime_generation_id: GENERATION.to_owned(),
                        profile_digest: DIGEST.to_owned(),
                    },
                );
            }
        }

        let verified = wait_for_marker_injections(
            vec![
                (InjectionArchitecture::X86, marker(7)),
                (InjectionArchitecture::X64, marker(8)),
            ],
            |architecture, target| telemetry.injected(architecture, target, GENERATION, DIGEST),
            || panic!("both markers are already recorded"),
        );

        assert_eq!(verified, Ok(true));
    }

    #[test]
    fn smoke_keeps_waiting_for_the_architecture_that_is_still_missing() {
        let mut polls = 0;
        let verified = wait_for_marker_injections(
            vec![
                (InjectionArchitecture::X86, marker(7)),
                (InjectionArchitecture::X64, marker(8)),
            ],
            |architecture, _| architecture == InjectionArchitecture::X86,
            || {
                polls += 1;
                Ok(polls < 3)
            },
        );

        assert_eq!(verified, Ok(false));
        assert_eq!(polls, 3);
    }

    #[test]
    fn smoke_stops_when_a_marker_is_gone() {
        let verified = wait_for_marker_injections(
            vec![(InjectionArchitecture::X64, marker(8))],
            |_, _| false,
            || Err("the fixed migration marker exited before injection".to_owned()),
        );

        assert!(verified.unwrap_err().contains("exited before injection"));
    }

    #[test]
    fn oversized_protected_runtime_component_is_rejected_before_generation() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "mactype-protected-runtime-generation-{}-{unique}",
            std::process::id()
        ));
        fs::create_dir_all(&root).unwrap();
        for name in IMMUTABLE_RUNTIME_FILES {
            fs::write(root.join(name), b"runtime component").unwrap();
        }
        fs::OpenOptions::new()
            .write(true)
            .open(root.join(IMMUTABLE_RUNTIME_FILES[0]))
            .unwrap()
            .set_len(MAX_RUNTIME_FILE_BYTES as u64 + 1)
            .unwrap();

        let error = runtime_generation_id_from_root(&root).unwrap_err();

        assert!(error.contains("byte limit"), "{error}");
        fs::remove_dir_all(root).unwrap();
    }
}
