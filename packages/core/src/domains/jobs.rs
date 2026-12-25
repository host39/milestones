//! Only compiled handlers may be scheduled. Database rows never identify executable code.
#[derive(Clone, Copy)]
pub enum Job {
    PurgeAuth,
    PurgeAudit,
    GenerateIterations,
    CaptureProjectProgress,
    VaultCleanup,
}

impl Job {
    pub fn name(self) -> &'static str {
        match self {
            Self::PurgeAuth => "auth.purge",
            Self::PurgeAudit => "audit.purge",
            Self::CaptureProjectProgress => "projects.capture-progress",
            Self::GenerateIterations => "iterations.generate",
            Self::VaultCleanup => "vault.cleanup",
        }
    }

    pub fn cadence_seconds(self) -> i32 {
        match self {
            Self::PurgeAuth | Self::PurgeAudit | Self::CaptureProjectProgress => 3600,
            Self::GenerateIterations => 60,
            Self::VaultCleanup => 15,
        }
    }
}

#[derive(Clone, Copy)]
pub enum JobFailure {
    Handler,
    Timeout,
}

impl JobFailure {
    pub fn code(self) -> &'static str {
        match self {
            Self::Handler => "handler_failed",
            Self::Timeout => "timed_out",
        }
    }
}

/// Double from one minute up to one hour.
pub fn retry_seconds(previous_failures: i32) -> i32 {
    (60 << previous_failures.clamp(0, 6)).min(3600)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retries_are_bounded() {
        assert_eq!(
            [0, 1, 5, 6, i32::MAX].map(retry_seconds),
            [60, 120, 1920, 3600, 3600]
        );
    }
}
