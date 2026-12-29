//! The presence provider of this platform, as far as it can be tested without a human.

use ade_kernel::presence::{platform_verifier, NoPresence, PresenceFailure, PresenceVerifier};
use std::time::Duration;

/// Exercises the real system interface. Asking whether it is available never opens a prompt.
#[test]
fn asking_for_availability_is_safe_and_repeatable() {
    let verifier = platform_verifier();
    let first = verifier.is_available();
    assert_eq!(verifier.is_available(), first);
    if !cfg!(target_os = "macos") {
        assert!(!first);
    }
}

#[test]
fn without_a_provider_nothing_counts_as_presence() {
    assert!(!NoPresence.is_available());
    assert_eq!(
        NoPresence.confirm(1, "x", Duration::from_secs(1)),
        Err(PresenceFailure::Unavailable)
    );
}
