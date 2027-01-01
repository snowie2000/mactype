use mactype_service_contract::{LEGACY_SERVICE_NAME, StructuredServiceError};
use mactype_service_platform::{
    ServiceAccess, ServiceControlManager, ServiceHandle, ServiceManagerAccess, ServiceState,
};
use windows_sys::Win32::Foundation::ERROR_SERVICE_DOES_NOT_EXIST;

use crate::LegacyServiceRuntimeState;

pub(super) struct ServiceManager(ServiceControlManager);

impl ServiceManager {
    pub(super) fn open() -> Result<Self, StructuredServiceError> {
        ServiceControlManager::connect(ServiceManagerAccess::Connect)
            .map(Self)
            .map_err(|error| {
                StructuredServiceError::new(
                    "scm-inspection-unavailable",
                    "the Service Control Manager could not be opened for inspection",
                    error.raw_os_error(),
                )
            })
    }

    pub(super) fn service_image(&self, name: &str) -> Result<String, StructuredServiceError> {
        let service = self.open_service(name, ServiceAccess::QueryConfig)?;
        let config = service.config().map_err(|error| {
            StructuredServiceError::new(
                "open-service-config-unavailable",
                "the open service ImagePath could not be read",
                error.raw_os_error(),
            )
        })?;
        if config.image_path.is_empty() {
            return Err(StructuredServiceError::new(
                "open-service-config-invalid",
                "the open service ImagePath is empty or invalid",
                None,
            ));
        }
        Ok(config.image_path)
    }

    pub(super) fn legacy_state(&self) -> Result<LegacyServiceRuntimeState, StructuredServiceError> {
        let service = match self.0.open(LEGACY_SERVICE_NAME, ServiceAccess::QueryStatus) {
            Ok(Some(service)) => service,
            Ok(None) => return Ok(LegacyServiceRuntimeState::Absent),
            Err(error) => {
                return Err(StructuredServiceError::new(
                    "legacy-service-inspection-failed",
                    "the legacy service state could not be inspected",
                    error.raw_os_error(),
                ));
            }
        };
        let status = service.status().map_err(|error| {
            StructuredServiceError::new(
                "legacy-service-inspection-failed",
                "the legacy service state could not be read",
                error.raw_os_error(),
            )
        })?;
        Ok(match status.state {
            ServiceState::Stopped => LegacyServiceRuntimeState::Stopped,
            ServiceState::StartPending => LegacyServiceRuntimeState::StartPending,
            ServiceState::Running => LegacyServiceRuntimeState::Running,
            _ => LegacyServiceRuntimeState::Unknown,
        })
    }

    fn open_service(
        &self,
        name: &str,
        access: ServiceAccess,
    ) -> Result<ServiceHandle, StructuredServiceError> {
        const CODE: &str = "open-service-config-unavailable";
        const MESSAGE: &str = "the fixed open service registration could not be opened";
        match self.0.open(name, access) {
            Ok(Some(service)) => Ok(service),
            Ok(None) => Err(StructuredServiceError::new(
                CODE,
                MESSAGE,
                Some(ERROR_SERVICE_DOES_NOT_EXIST as i32),
            )),
            Err(error) => Err(StructuredServiceError::new(
                CODE,
                MESSAGE,
                error.raw_os_error(),
            )),
        }
    }
}
