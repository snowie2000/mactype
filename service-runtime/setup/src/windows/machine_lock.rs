mod security;

use std::time::{Duration, Instant};

use mactype_service_platform::{MutexAcquisition, NamedMutex, NamedPipeServer, SecurityDescriptor};
use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_INVALID_HANDLE, ERROR_PIPE_BUSY};

use crate::SetupError;

const SETUP_MUTEX_NAME: &str = "Global\\MacTypeControlCenter.Setup.v1";
const SETUP_PIPE: &str = r"\\.\pipe\ProtectedPrefix\Administrators\MacTypeControlCenter.Setup.v2";
const SETUP_MUTEX_TIMEOUT: Duration = Duration::from_secs(30);

// NPFS restricts creation under this prefix to Administrators and SYSTEM.
// The single server instance is the lock; it never serves a client.
#[derive(Debug)]
pub(super) struct MachineSetupLock {
    _instance: NamedPipeServer,
    _legacy: Option<NamedMutex>,
}

impl MachineSetupLock {
    pub(super) fn acquire() -> Result<Self, SetupError> {
        Self::acquire_with_timeout(SETUP_MUTEX_TIMEOUT)
    }

    #[cfg(test)]
    pub(super) fn acquire_for_test(timeout: Duration) -> Result<Self, SetupError> {
        Self::acquire_with_timeout(timeout)
    }

    #[cfg(test)]
    fn acquire_named_for_test(name: &str, timeout: Duration) -> Result<Self, SetupError> {
        let pipe = format!(r"\\.\pipe\{name}");
        Self::acquire_named_with_timeout(name, &pipe, "D:P(A;;GA;;;AU)", timeout)
    }

    fn acquire_with_timeout(timeout: Duration) -> Result<Self, SetupError> {
        Self::acquire_named_with_timeout(
            SETUP_MUTEX_NAME,
            SETUP_PIPE,
            "D:P(A;;GA;;;SY)(A;;GA;;;BA)",
            timeout,
        )
    }

    fn acquire_named_with_timeout(
        name: &str,
        pipe: &str,
        sddl: &str,
        timeout: Duration,
    ) -> Result<Self, SetupError> {
        let deadline = Instant::now() + timeout;
        let legacy = legacy_lock(name, deadline)?;
        let descriptor = SecurityDescriptor::from_sddl(sddl)?;
        loop {
            match NamedPipeServer::create(pipe, &descriptor, 0) {
                Ok(instance) => {
                    return Ok(Self {
                        _instance: instance,
                        _legacy: legacy,
                    });
                }
                Err(error)
                    if matches!(
                        error.raw_os_error().map(|code| code as u32),
                        Some(ERROR_PIPE_BUSY | ERROR_ACCESS_DENIED)
                    ) =>
                {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        return Err(lock_timeout());
                    }
                    // WaitNamedPipe waits for a listener, not for the name to become free.
                    std::thread::sleep(remaining.min(Duration::from_millis(25)));
                }
                Err(error) => return Err(SetupError::Io(error)),
            }
        }
    }
}

fn legacy_lock(name: &str, deadline: Instant) -> Result<Option<NamedMutex>, SetupError> {
    let descriptor = security::machine_setup_lock_descriptor()?;
    let mutex = match NamedMutex::create(name, &descriptor) {
        Ok(mutex) => mutex,
        Err(error)
            if matches!(
                error.raw_os_error().map(|code| code as u32),
                Some(ERROR_ACCESS_DENIED | ERROR_INVALID_HANDLE)
            ) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(SetupError::Io(error)),
    };
    match security::verify_machine_setup_lock(mutex.handle()) {
        Ok(()) => match mutex.acquire(deadline.saturating_duration_since(Instant::now()))? {
            MutexAcquisition::Acquired | MutexAcquisition::Abandoned => {}
            MutexAcquisition::TimedOut => return Err(lock_timeout()),
        },
        // Keep an opened foreign name pinned so a v1 setup cannot replace it.
        Err(SetupError::Runtime(_)) => {}
        Err(error) => return Err(error),
    }
    Ok(Some(mutex))
}

fn lock_timeout() -> SetupError {
    SetupError::Runtime(
        "another machine setup operation did not finish before the bounded wait expired".to_owned(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_MUTEX_ID: AtomicU64 = AtomicU64::new(0);

    fn unique_mutex_name(label: &str) -> String {
        format!(
            "Global\\MacTypeControlCenter.Setup.test.{}.{}.{}",
            std::process::id(),
            TEST_MUTEX_ID.fetch_add(1, Ordering::Relaxed),
            label
        )
    }

    #[test]
    fn precreated_setup_name_does_not_block_or_bypass_serialization() {
        for (label, sddl) in [("open", "D:P(A;;GA;;;WD)"), ("denied", "D:P(D;;GA;;;WD)")] {
            let name = unique_mutex_name(label);
            let descriptor = SecurityDescriptor::from_sddl(sddl).unwrap();
            let foreign = NamedMutex::create(&name, &descriptor).unwrap();
            let timeout = Duration::from_millis(25);
            let guard = MachineSetupLock::acquire_named_for_test(&name, timeout).unwrap();
            std::thread::scope(|scope| {
                scope.spawn(|| {
                    let error =
                        MachineSetupLock::acquire_named_for_test(&name, timeout).unwrap_err();
                    assert!(
                        error
                            .to_string()
                            .contains("another machine setup operation")
                    );
                });
            });
            drop(guard);
            drop(foreign);
        }
    }
}
