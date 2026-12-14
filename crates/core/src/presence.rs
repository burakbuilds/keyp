#[cfg(any(target_os = "macos", windows))]
use crate::Error;
use crate::Result;

/// Whether this session can show a prompt; SSH sessions and background jobs cannot.
#[cfg(target_os = "macos")]
pub(crate) fn has_gui() -> bool {
    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
        fn SessionGetInfo(session: u32, id: *mut u32, attributes: *mut u32) -> i32;
    }
    const CALLER_SESSION: u32 = u32::MAX;
    const HAS_GRAPHIC_ACCESS: u32 = 0x10;

    let (mut id, mut attributes) = (0, 0);
    let status = unsafe { SessionGetInfo(CALLER_SESSION, &mut id, &mut attributes) };
    status != 0 || attributes & HAS_GRAPHIC_ACCESS != 0
}

#[cfg(target_os = "macos")]
pub fn confirm(reason: &str) -> Result<()> {
    use block2::RcBlock;
    use objc2::runtime::Bool;
    use objc2_foundation::{NSError, NSString};
    use objc2_local_authentication::{LAContext, LAPolicy};

    // Also keeps a remote session from raising a prompt that someone at the screen might approve.
    if !has_gui() {
        return Err(Error::Denied(
            "this SSH or background session cannot show the macOS prompt; for headless use, \
             create a passphrase vault with `keyp init --passphrase`"
                .into(),
        ));
    }
    let (sender, receiver) = std::sync::mpsc::channel();
    let reply = RcBlock::new(move |success: Bool, error: *mut NSError| {
        let outcome = if success.as_bool() {
            Ok(())
        } else {
            Err(unsafe { error.as_ref() }
                .map(|error| error.localizedDescription().to_string())
                .unwrap_or_default())
        };
        let _ = sender.send(outcome);
    });
    let context = unsafe { LAContext::new() };
    unsafe {
        context.evaluatePolicy_localizedReason_reply(
            LAPolicy::DeviceOwnerAuthentication,
            &NSString::from_str(reason),
            &reply,
        );
    }
    receiver
        .recv()
        .unwrap_or_else(|_| Err("no reply from the system".into()))
        .map_err(Error::Denied)
}

/// Windows Hello. When Hello is not set up there is nothing to prompt with, so this succeeds, as
/// on Linux.
#[cfg(windows)]
pub fn confirm(reason: &str) -> Result<()> {
    use windows::Foundation::IAsyncOperation;
    use windows::Security::Credentials::UI::{
        UserConsentVerificationResult as Outcome, UserConsentVerifier,
        UserConsentVerifierAvailability as Availability,
    };
    use windows::Win32::System::WinRT::IUserConsentVerifierInterop;
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    use windows::core::{HSTRING, factory};

    let failed = |error: windows::core::Error| Error::Denied(error.message());
    let denied = |why: &str| Err(Error::Denied(why.into()));
    const BUSY: &str = "Windows Hello is busy; try again";

    let availability = UserConsentVerifier::CheckAvailabilityAsync()
        .and_then(|operation| operation.join())
        .map_err(failed)?;
    match availability {
        Availability::Available => {}
        Availability::DeviceBusy => return denied(BUSY),
        _ => return Ok(()),
    }
    // A desktop process has to name the window that owns the dialog, or it opens behind others.
    let verifier = factory::<UserConsentVerifier, IUserConsentVerifierInterop>().map_err(failed)?;
    let message = HSTRING::from(format!("keyp is trying to {reason}"));
    let operation: IAsyncOperation<Outcome> =
        unsafe { verifier.RequestVerificationForWindowAsync(GetForegroundWindow(), &message) }
            .map_err(failed)?;
    match operation.join().map_err(failed)? {
        Outcome::Verified => Ok(()),
        Outcome::DeviceBusy => denied(BUSY),
        Outcome::RetriesExhausted => denied("too many failed attempts"),
        _ => denied("the Windows Hello prompt was not completed"),
    }
}

/// Linux has no system-wide presence prompt.
#[cfg(not(any(target_os = "macos", windows)))]
pub fn confirm(_reason: &str) -> Result<()> {
    Ok(())
}
