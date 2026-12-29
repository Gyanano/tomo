//! Asks the operating system whether a human is present (`docs/ade-spec.md` v2.2 §6.3 B54).
//!
//! The kernel process calls the provider itself. Neither a request body nor the web page carries
//! the outcome, and nothing here can produce `PresenceEvidence`: only `ade-policy` does.

use std::sync::Arc;
use std::time::Duration;

use ade_policy::PresenceAttestation;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresenceFailure {
    /// There is no provider, or it cannot show a prompt (for example in an SSH session).
    Unavailable,
    /// The human cancelled, failed or did not answer in time.
    Denied,
}

pub trait PresenceVerifier: Send + Sync {
    fn is_available(&self) -> bool;

    /// Blocks until the human answers or `timeout` passes. `reason` is shown in the prompt.
    fn confirm(
        &self,
        nonce: u128,
        reason: &str,
        timeout: Duration,
    ) -> Result<PresenceAttestation, PresenceFailure>;
}

/// Used where no provider exists. Everything that needs presence is refused.
pub struct NoPresence;

impl PresenceVerifier for NoPresence {
    fn is_available(&self) -> bool {
        false
    }

    fn confirm(
        &self,
        _: u128,
        _: &str,
        _: Duration,
    ) -> Result<PresenceAttestation, PresenceFailure> {
        Err(PresenceFailure::Unavailable)
    }
}

/// Provider of this platform. Unit tests never reach a real prompt.
pub fn platform_verifier() -> Arc<dyn PresenceVerifier> {
    #[cfg(all(target_os = "macos", not(test)))]
    return Arc::new(macos::LocalAuthentication);
    #[cfg(not(all(target_os = "macos", not(test))))]
    Arc::new(NoPresence)
}

#[cfg(target_os = "macos")]
#[cfg_attr(test, allow(dead_code))]
mod macos {
    use std::sync::mpsc;
    use std::time::Duration;

    use ade_policy::{PresenceAttestation, PresenceProvider};
    use block2::RcBlock;
    use objc2::rc::{autoreleasepool, Retained};
    use objc2::runtime::{AnyClass, AnyObject, Bool};
    use objc2::msg_send;
    use objc2_foundation::{NSError, NSString};

    use super::{PresenceFailure, PresenceVerifier};

    #[link(name = "LocalAuthentication", kind = "framework")]
    extern "C" {}

    #[link(name = "Security", kind = "framework")]
    extern "C" {
        fn SessionGetInfo(session: u32, session_id: *mut u32, attributes: *mut u32) -> i32;
    }

    const CALLER_SECURITY_SESSION: u32 = u32::MAX;
    const SESSION_HAS_GRAPHIC_ACCESS: u32 = 0x10;

    /// `LAPolicyDeviceOwnerAuthentication`: Touch ID, Apple Watch or the account password.
    const DEVICE_OWNER_AUTHENTICATION: isize = 2;

    // `LAError` codes that mean "nobody could be asked", not "the human said no".
    const PASSCODE_NOT_SET: isize = -5;
    const NOT_INTERACTIVE: isize = -1004;

    /// A new `LAContext` per question. Reuse of an earlier authentication is switched off, so the
    /// answer is never a cached one.
    fn new_context() -> Option<Retained<AnyObject>> {
        let class = AnyClass::get(c"LAContext")?;
        // SAFETY: `+new` returns an owned object and takes no arguments. The setter takes an
        // `NSTimeInterval`, which is a `double`.
        unsafe {
            let context: Option<Retained<AnyObject>> = msg_send![class, new];
            let context = context?;
            let _: () = msg_send![&*context, setTouchIDAuthenticationAllowableReuseDuration: 0.0f64];
            Some(context)
        }
    }

    /// `false` in SSH sessions and other sessions without a desktop.
    fn has_desktop_session() -> bool {
        let (mut id, mut attributes) = (0u32, 0u32);
        // SAFETY: both pointers refer to live `u32` values for the duration of the call.
        let status =
            unsafe { SessionGetInfo(CALLER_SECURITY_SESSION, &mut id, &mut attributes) };
        status == 0 && attributes & SESSION_HAS_GRAPHIC_ACCESS != 0
    }

    pub struct LocalAuthentication;

    impl PresenceVerifier for LocalAuthentication {
        fn is_available(&self) -> bool {
            has_desktop_session()
                && autoreleasepool(|_| {
                    new_context().is_some_and(|context| {
                        // SAFETY: the signature is `(NSInteger, NSError **) -> BOOL`, and a null
                        // error pointer is allowed.
                        let ok: Bool = unsafe {
                            msg_send![
                                &*context,
                                canEvaluatePolicy: DEVICE_OWNER_AUTHENTICATION,
                                error: std::ptr::null_mut::<*mut NSError>()
                            ]
                        };
                        ok.as_bool()
                    })
                })
        }

        fn confirm(
            &self,
            nonce: u128,
            reason: &str,
            timeout: Duration,
        ) -> Result<PresenceAttestation, PresenceFailure> {
            if !self.is_available() {
                return Err(PresenceFailure::Unavailable);
            }
            autoreleasepool(|_| {
                let context = new_context().ok_or(PresenceFailure::Unavailable)?;
                let (answer, answered) = mpsc::channel::<Result<(), isize>>();
                let reply = RcBlock::new(move |ok: Bool, error: *mut NSError| {
                    // SAFETY: LocalAuthentication passes null or a valid error that outlives the
                    // call.
                    let code = unsafe { error.as_ref() }.map_or(0, NSError::code);
                    let _ = answer.send(if ok.as_bool() { Ok(()) } else { Err(code) });
                });
                let reason = NSString::from_str(reason);
                // SAFETY: the signature is `(NSInteger, NSString *, void (^)(BOOL, NSError *))`.
                // LocalAuthentication copies the block.
                let _: () = unsafe {
                    msg_send![
                        &*context,
                        evaluatePolicy: DEVICE_OWNER_AUTHENTICATION,
                        localizedReason: &*reason,
                        reply: &*reply
                    ]
                };
                let outcome = answered.recv_timeout(timeout);
                // Ends the prompt if it is still open, and drops the authentication.
                // SAFETY: `invalidate` takes no arguments and returns nothing.
                let _: () = unsafe { msg_send![&*context, invalidate] };
                match outcome {
                    Ok(Ok(())) => Ok(PresenceAttestation {
                        provider: PresenceProvider::LocalOs,
                        nonce,
                        cached: false,
                    }),
                    Ok(Err(PASSCODE_NOT_SET | NOT_INTERACTIVE)) => Err(PresenceFailure::Unavailable),
                    _ => Err(PresenceFailure::Denied),
                }
            })
        }
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use std::sync::Mutex;

    use ade_policy::PresenceProvider;

    use super::*;

    /// Deterministic provider. Answers every question the same way and records the prompts.
    pub struct ScriptedPresence {
        pub answer: Result<(), PresenceFailure>,
        pub cached: bool,
        pub prompts: Mutex<Vec<(u128, String)>>,
    }

    impl ScriptedPresence {
        pub fn new(answer: Result<(), PresenceFailure>) -> Self {
            Self { answer, cached: false, prompts: Mutex::new(Vec::new()) }
        }
    }

    impl PresenceVerifier for ScriptedPresence {
        fn is_available(&self) -> bool {
            self.answer != Err(PresenceFailure::Unavailable)
        }

        fn confirm(
            &self,
            nonce: u128,
            reason: &str,
            _: Duration,
        ) -> Result<PresenceAttestation, PresenceFailure> {
            self.prompts.lock().unwrap().push((nonce, reason.to_string()));
            self.answer.map(|()| PresenceAttestation {
                provider: PresenceProvider::LocalOs,
                nonce,
                cached: self.cached,
            })
        }
    }
}
