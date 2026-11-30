use std::{collections::BTreeMap, future::Future, pin::Pin, sync::Arc};

use async_trait::async_trait;
use blehub::BleBackend;
use bleng::Bleng;

use super::{scan::SessionEventProjection, types::*};
use crate::recovery::RecoveryContext;
use crate::{
    PlatformActionResult, PlatformOwnerSession, PlatformOwnerSessionFactory,
    PlatformRecoveryAction, ResourceSnapshot, SessionObservationProjection, SupervisorError,
};
/// Foreign implementation of one native platform session.
///
/// `execute_recovery_action` receives only platform-owned actions. Owner
/// retirement and fresh-owner assembly stay inside the Rust supervisor.
#[uniffi::export(foreign)]
#[async_trait]
pub trait ForeignPlatformOwnerSession: Send + Sync {
    fn context(&self) -> ForeignOwnerContext;

    fn backend(&self) -> Arc<dyn BleBackend>;

    fn dispose_unassembled(&self) -> Result<(), SupervisorFfiError>;

    /// The same single reader feeds this Rust-created, owner-bound projection.
    fn start_event_reader(
        &self,
        owner: Arc<Bleng>,
        event_projection: Arc<SessionEventProjection>,
    ) -> Result<(), SupervisorFfiError>;

    /// Waits until the platform's event reader has drained after owner shutdown.
    async fn wait_event_reader_drained(&self) -> Result<(), SupervisorFfiError>;

    /// Native resource counts the platform still owns; zero after retirement.
    async fn resource_counts(&self) -> Result<Vec<ForeignResourceCount>, SupervisorFfiError>;

    /// Executes one platform-specific recovery action, fenced by `sequence`.
    ///
    /// Same sequence + same action is idempotent: return the same evidence instead of
    /// re-executing the platform work.
    async fn execute_recovery_action(
        &self,
        sequence: RecoverySequence,
        action: ForeignPlatformRecoveryAction,
    ) -> Result<ForeignPlatformActionResult, SupervisorFfiError>;
}

/// Foreign factory that creates native sessions for a requested context.
#[uniffi::export(foreign)]
pub trait ForeignPlatformOwnerSessionFactory: Send + Sync {
    /// Resource names owned by the platform and required to reach zero after retirement.
    fn required_zero_resource_names(&self) -> Vec<String>;

    fn create(
        &self,
        context: ForeignOwnerContext,
    ) -> Result<Arc<dyn ForeignPlatformOwnerSession>, SupervisorFfiError>;
}

/// Rust adapter from the foreign factory to the core supervisor contract.
pub struct ForeignPlatformOwnerSessionFactoryAdapter {
    factory: Arc<dyn ForeignPlatformOwnerSessionFactory>,
}

impl ForeignPlatformOwnerSessionFactoryAdapter {
    pub fn new(factory: Arc<dyn ForeignPlatformOwnerSessionFactory>) -> Self {
        Self { factory }
    }
}

impl PlatformOwnerSessionFactory for ForeignPlatformOwnerSessionFactoryAdapter {
    fn required_zero_resource_names(&self) -> std::collections::BTreeSet<String> {
        self.factory
            .required_zero_resource_names()
            .into_iter()
            .collect()
    }

    fn create(
        &self,
        context: &RecoveryContext,
    ) -> Result<Box<dyn PlatformOwnerSession>, SupervisorError> {
        let requested = ForeignOwnerContext::from(context);
        let session = self
            .factory
            .create(requested)
            .map_err(SupervisorFfiError::into_supervisor)?;
        let actual = RecoveryContext::try_from(session.context())
            .map_err(SupervisorFfiError::into_supervisor)
            .and_then(|actual| {
                if actual == *context {
                    Ok(actual)
                } else {
                    Err(SupervisorError::PlatformContextMismatch)
                }
            });
        let actual = match actual {
            Ok(actual) => actual,
            Err(primary_error) => {
                // The foreign factory already created a session, but no backend has
                // transferred to BLeng. Arc destruction is not native disposal.
                return Err(match session.dispose_unassembled() {
                    Ok(()) => primary_error,
                    Err(cleanup_error) => SupervisorError::StartupCleanup {
                        primary_error: primary_error.to_string(),
                        cleanup_error: cleanup_error.to_string(),
                    },
                });
            }
        };
        Ok(Box::new(ForeignPlatformOwnerSessionAdapter {
            session,
            context: actual,
        }))
    }
}

struct ForeignPlatformOwnerSessionAdapter {
    session: Arc<dyn ForeignPlatformOwnerSession>,
    context: RecoveryContext,
}

impl PlatformOwnerSession for ForeignPlatformOwnerSessionAdapter {
    fn context(&self) -> &RecoveryContext {
        &self.context
    }

    fn backend(&self) -> Arc<dyn BleBackend> {
        self.session.backend()
    }

    fn dispose_unassembled(&self) -> Result<(), SupervisorError> {
        self.session
            .dispose_unassembled()
            .map_err(SupervisorFfiError::into_supervisor)
    }

    fn start_event_reader(
        &self,
        owner: Arc<Bleng>,
        event_projection: Arc<SessionObservationProjection>,
    ) -> Result<(), SupervisorError> {
        self.session
            .start_event_reader(owner, SessionEventProjection::new(event_projection))
            .map_err(SupervisorFfiError::into_supervisor)
    }

    fn wait_event_reader_drained(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<(), SupervisorError>> + Send + '_>> {
        let session = Arc::clone(&self.session);
        Box::pin(async move {
            session
                .wait_event_reader_drained()
                .await
                .map_err(SupervisorFfiError::into_supervisor)
        })
    }

    fn resource_counts(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<ResourceSnapshot, SupervisorError>> + Send + '_>> {
        let session = Arc::clone(&self.session);
        Box::pin(async move {
            let counts = session
                .resource_counts()
                .await
                .map_err(SupervisorFfiError::into_supervisor)?;
            let mut snapshot = BTreeMap::new();
            for resource in counts {
                if snapshot
                    .insert(resource.name.clone(), resource.count)
                    .is_some()
                {
                    return Err(SupervisorError::Platform {
                        detail: format!("duplicate resource name: {}", resource.name),
                    });
                }
            }
            Ok(snapshot)
        })
    }

    fn execute_recovery_action(
        &self,
        sequence: u64,
        action: PlatformRecoveryAction,
    ) -> Pin<Box<dyn Future<Output = Result<PlatformActionResult, SupervisorError>> + Send + '_>>
    {
        let session = Arc::clone(&self.session);
        Box::pin(async move {
            let result = session
                .execute_recovery_action(RecoverySequence { value: sequence }, action.into())
                .await
                .map_err(SupervisorFfiError::into_supervisor)?;
            Ok(PlatformActionResult {
                sequence: result.sequence.value,
                signal: result
                    .signal
                    .try_into()
                    .map_err(SupervisorFfiError::into_supervisor)?,
            })
        })
    }
}
