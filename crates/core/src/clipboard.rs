use std::thread::sleep;
use std::time::Duration;

use crate::{Error, Result};

/// Puts `value` on the clipboard, calls `ready`, then blocks for `ttl` and clears the clipboard
/// unless something else was copied meanwhile. The process must stay alive for the whole call.
#[cfg(target_os = "macos")]
pub fn hold(value: &str, ttl: Duration, ready: impl FnOnce()) -> Result<()> {
    let pasteboard = objc2_app_kit::NSPasteboard::generalPasteboard();
    hold_on(&pasteboard, value, ttl, ready)
}

#[cfg(target_os = "macos")]
fn hold_on(
    pasteboard: &objc2_app_kit::NSPasteboard,
    value: &str,
    ttl: Duration,
    ready: impl FnOnce(),
) -> Result<()> {
    use objc2_app_kit::{NSPasteboardContentsOptions, NSPasteboardTypeString};
    use objc2_foundation::{NSString, ns_string};

    let change = objc2::rc::autoreleasepool(|_| {
        // Current host only keeps the key off Universal Clipboard, i.e. other Apple devices.
        let change = pasteboard
            .prepareForNewContentsWithOptions(NSPasteboardContentsOptions::CurrentHostOnly);
        // Asks clipboard managers not to record it.
        pasteboard.setString_forType(ns_string!(""), ns_string!("org.nspasteboard.ConcealedType"));
        pasteboard
            .setString_forType(&NSString::from_str(value), unsafe {
                NSPasteboardTypeString
            })
            .then_some(change)
    })
    .ok_or_else(|| Error::Clipboard("could not write to the pasteboard".into()))?;
    ready();
    sleep(ttl);
    // The change count avoids reading the pasteboard, which can raise a privacy prompt.
    if pasteboard.changeCount() == change {
        pasteboard.clearContents();
    }
    Ok(())
}

/// Puts `value` on the clipboard, calls `ready`, then blocks for `ttl` and clears the clipboard
/// unless something else was copied meanwhile. The process must stay alive for the whole call.
#[cfg(not(target_os = "macos"))]
pub fn hold(value: &str, ttl: Duration, ready: impl FnOnce()) -> Result<()> {
    let failed = |error: arboard::Error| Error::Clipboard(error.to_string());
    let mut clipboard = arboard::Clipboard::new().map_err(failed)?;
    let set = clipboard.set();
    #[cfg(windows)]
    let set = {
        use arboard::SetExtWindows;
        set.exclude_from_history().exclude_from_cloud()
    };
    #[cfg(unix)]
    let set = arboard::SetExtLinux::exclude_from_history(set);
    set.text(value).map_err(failed)?;
    ready();
    sleep(ttl);
    // Clear when in doubt: an unreadable clipboard may still hold the key.
    let replaced = match clipboard.get_text() {
        Ok(current) => current != value,
        Err(error) => matches!(error, arboard::Error::ContentNotAvailable),
    };
    if !replaced {
        clipboard.clear().map_err(failed)?;
    }
    Ok(())
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString};
    use objc2_foundation::{NSString, ns_string};

    use super::*;

    fn text(pasteboard: &NSPasteboard) -> Option<String> {
        pasteboard
            .stringForType(unsafe { NSPasteboardTypeString })
            .map(|text| text.to_string())
    }

    // A private pasteboard, so the test never touches the user's clipboard.
    #[test]
    fn holds_the_value_then_clears_only_its_own() {
        let pasteboard = NSPasteboard::pasteboardWithUniqueName();
        let mut held = None;
        hold_on(&pasteboard, "sk-test", Duration::ZERO, || {
            held = text(&pasteboard)
        })
        .unwrap();
        assert_eq!(held.as_deref(), Some("sk-test"));
        assert_eq!(text(&pasteboard), None);

        hold_on(&pasteboard, "sk-test", Duration::ZERO, || {
            pasteboard.clearContents();
            pasteboard.setString_forType(&NSString::from_str("sk-test"), unsafe {
                NSPasteboardTypeString
            });
            pasteboard.setString_forType(ns_string!("x"), ns_string!("public.html"));
        })
        .unwrap();
        assert_eq!(text(&pasteboard).as_deref(), Some("sk-test"));
        let _: () = unsafe { objc2::msg_send![&*pasteboard, releaseGlobally] };
    }
}
