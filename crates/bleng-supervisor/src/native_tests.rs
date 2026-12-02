//! The native session factory's two shapes.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use blehub::{AdapterState, BleBackend, Platform};
use blehub_testkit::environment::FakeBackend;

use super::{NativeSessionFactory, PlatformOwnerSessionFactory, RecoveryContext};

/// One owner generation's fencing context, as the supervisor would hand it to a factory.
fn recovery_context(generation: u64) -> RecoveryContext {
    RecoveryContext::new(
        crate::OwnerBackendIdentity::new("host", "fake").expect("a backend identity"),
        crate::OwnerGeneration::new(generation).expect("a generation"),
        crate::RecoveryAttemptId::new(generation).expect("an attempt"),
    )
}

/// A mobile image's factory builds a backend per owner generation, because a fresh-owner recovery
/// needs a new one: the retired backend's native state is gone. The session code is the same one
/// the desktop host uses, so there is no second drain path.
#[test]
fn a_constructor_factory_builds_a_backend_per_owner_generation() {
    let built = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&built);
    let factory = NativeSessionFactory::from_constructor(move || {
        counter.fetch_add(1, Ordering::SeqCst);
        Ok(Arc::new(FakeBackend::new()) as Arc<dyn BleBackend>)
    });

    let first = factory
        .create(&recovery_context(1))
        .expect("the initial generation builds its backend");
    let second = factory
        .create(&recovery_context(2))
        .expect("a fresh generation builds a backend of its own");
    assert_eq!(built.load(Ordering::SeqCst), 2);
    assert_ne!(first.context(), second.context());
    assert_eq!(second.context(), &recovery_context(2));
}

/// The desktop shape stays one-owner: a second `create` is a refusal, not a silently different
/// radio behind the same owner identity.
#[test]
fn an_owned_backend_factory_refuses_a_second_owner() {
    let factory = NativeSessionFactory::from_backend(Arc::new(FakeBackend::new()));
    let first = factory
        .create(&recovery_context(1))
        .expect("the initial owner exists");
    assert_eq!(first.context(), &recovery_context(1));
    assert!(factory.create(&recovery_context(2)).is_err());
}

/// A constructor that fails is reported with the platform's own message, and the supervisor sees a
/// platform failure rather than a session that exists but cannot answer.
#[test]
fn a_failing_constructor_is_a_platform_failure() {
    let factory = NativeSessionFactory::from_constructor(|| {
        Err(blehub::BleHubError::BackendAssembly {
            detail: "this image has no radio".to_owned(),
        })
    });
    let error = factory
        .create(&recovery_context(1))
        .err()
        .expect("the constructor refuses");
    assert!(format!("{error}").contains("this image has no radio"));
}

/// The advertised state is part of the session's own capability set, so a backend built by the
/// constructor is not a stub with a name.
#[test]
fn a_constructed_backend_answers_capabilities() {
    let factory = NativeSessionFactory::from_constructor(|| {
        Ok(Arc::new(FakeBackend::new()) as Arc<dyn BleBackend>)
    });
    let session = factory
        .create(&recovery_context(1))
        .expect("the backend is built");
    let capabilities = session
        .backend()
        .capabilities()
        .expect("the backend answers");
    assert_eq!(capabilities.platform, Platform::Test);
    let _ = AdapterState::PoweredOn;
}
