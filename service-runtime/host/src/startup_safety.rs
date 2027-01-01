use mactype_service_contract::StructuredServiceError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LegacyServiceRuntimeState {
    Absent,
    Stopped,
    StartPending,
    Running,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StartupSafetySnapshot {
    pub app_init32_enabled: bool,
    pub app_init64_enabled: bool,
    pub legacy_state: LegacyServiceRuntimeState,
    pub open_service_image_owned: bool,
}

impl StartupSafetySnapshot {
    pub fn validate(&self) -> Result<(), StructuredServiceError> {
        if self.app_init32_enabled || self.app_init64_enabled {
            return Err(StructuredServiceError::new(
                "appinit-conflict",
                "enabled AppInit injection conflicts with the open service",
                None,
            ));
        }
        if !matches!(
            self.legacy_state,
            LegacyServiceRuntimeState::Absent | LegacyServiceRuntimeState::Stopped
        ) {
            return Err(StructuredServiceError::new(
                "legacy-service-conflict",
                "the legacy MacType service must be stopped before the open service becomes ready",
                None,
            ));
        }
        if !self.open_service_image_owned {
            return Err(StructuredServiceError::new(
                "open-service-ownership-conflict",
                "the SCM service image is not the fixed active protected runtime",
                None,
            ));
        }
        Ok(())
    }
}
