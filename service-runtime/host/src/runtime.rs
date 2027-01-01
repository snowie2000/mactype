mod lifecycle;

use std::fmt;
use std::io;
use std::sync::Arc;

use mactype_service_contract::{ReadinessReport, StructuredServiceError};

pub trait HealthPublisher: Send + Sync {
    fn publish(&self, report: &mactype_service_contract::HealthReport) -> io::Result<()>;
}

#[derive(Debug, Clone)]
pub enum StartupError {
    Stopped(StructuredServiceError),
    Failed(StructuredServiceError),
}

impl From<StructuredServiceError> for StartupError {
    fn from(error: StructuredServiceError) -> Self {
        Self::Failed(error)
    }
}

impl StartupError {
    pub(crate) fn into_error(self) -> StructuredServiceError {
        match self {
            Self::Stopped(error) | Self::Failed(error) => error,
        }
    }
}

pub trait RuntimeInitializer: Send + Sync {
    fn initialize(&self) -> Result<InitializedRuntime, StartupError>;
}

pub trait StopSignal: Send + Sync {
    fn wait(&self) -> Result<(), StructuredServiceError>;

    fn wait_timeout(&self, _timeout: std::time::Duration) -> Result<bool, StructuredServiceError> {
        self.wait().map(|()| true)
    }

    fn stop_requested(&self) -> bool {
        false
    }

    fn take_session_change(&self) -> Option<crate::SessionChange> {
        None
    }
}

pub struct InitializedRuntime {
    pub active_profile_digest: Option<String>,
    pub readiness: ReadinessReport,
    driver: Option<Box<dyn RuntimeDriver>>,
}

impl InitializedRuntime {
    pub fn ready(active_profile_digest: Option<String>, readiness: ReadinessReport) -> Self {
        Self {
            active_profile_digest,
            readiness,
            driver: None,
        }
    }

    pub fn driven(
        active_profile_digest: Option<String>,
        readiness: ReadinessReport,
        driver: Box<dyn RuntimeDriver>,
    ) -> Self {
        Self {
            active_profile_digest,
            readiness,
            driver: Some(driver),
        }
    }
}

pub trait RuntimeHealthReporter {
    fn report(
        &self,
        health: mactype_service_contract::HealthState,
        readiness: ReadinessReport,
        injection: mactype_service_contract::InjectionTelemetry,
        last_error: Option<StructuredServiceError>,
    ) -> Result<(), StructuredServiceError>;
}

pub trait RuntimeDriver {
    fn run(
        &mut self,
        stop: &dyn StopSignal,
        health: &dyn RuntimeHealthReporter,
    ) -> Result<(), StructuredServiceError>;
}

#[derive(Debug)]
pub enum HostError {
    Io(io::Error),
    Runtime(StructuredServiceError),
}

impl fmt::Display for HostError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "service host I/O failed: {error}"),
            Self::Runtime(error) => write!(
                formatter,
                "service runtime failed at {}: {}",
                error.code, error.message
            ),
        }
    }
}

impl std::error::Error for HostError {}

impl From<io::Error> for HostError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}

pub struct ServiceRuntime<'a> {
    service_version: &'a str,
    events: Arc<dyn crate::HostEventSink>,
}

impl<'a> ServiceRuntime<'a> {
    pub fn new(service_version: &'a str, events: Arc<dyn crate::HostEventSink>) -> Self {
        Self {
            service_version,
            events,
        }
    }
}
