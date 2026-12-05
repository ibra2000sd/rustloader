//! What macOS asks Rustloader to open: a `magnet:` link clicked in a
//! browser, a `.torrent` file opened from Finder. winit 0.29 has no event
//! for either, so the method AppKit calls for both is added to winit's
//! application delegate, and what arrives is queued for the window.
//!
//! Nothing here reads, checks or starts anything: an address is text until
//! the window puts it through New Download's check.

use std::sync::OnceLock;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio::sync::Mutex;

/// A longer address is dropped: it is the longest magnet link that is read.
const LONGEST: usize = 64 * 1024;
/// How many addresses of one request are taken.
#[cfg(target_os = "macos")]
const MOST: usize = 32;

type Queue = (UnboundedSender<String>, Mutex<UnboundedReceiver<String>>);

fn queue() -> &'static Queue {
    static QUEUE: OnceLock<Queue> = OnceLock::new();
    QUEUE.get_or_init(|| {
        let (put, take) = unbounded_channel();
        (put, Mutex::new(take))
    })
}

// Called by the macOS delegate below and by the test: unused elsewhere.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn opened(address: String) {
    if address.len() <= LONGEST {
        let _ = queue().0.send(address);
    }
}

/// The next address macOS handed over, as it wrote it (`magnet:?…`,
/// `file:///…`). Waits for one.
pub async fn next() -> String {
    match queue().1.lock().await.recv().await {
        Some(address) => address,
        // The sender lives as long as the process.
        None => std::future::pending().await,
    }
}

/// Start taking what macOS asks the app to open. Call once the window's
/// event loop exists and before it runs; without one (tests, the command
/// line) it does nothing.
pub fn listen() {
    #[cfg(target_os = "macos")]
    macos::install();
}

#[cfg(target_os = "macos")]
mod macos {
    use objc2::runtime::{AnyClass, AnyObject, Sel};
    use objc2::{ffi, msg_send, sel};
    use std::ffi::{c_char, CStr};

    /// `-[NSApplicationDelegate application:openURLs:]` (macOS 10.13 and
    /// later): the files and the links of the schemes the bundle declares.
    extern "C" fn open_urls(_this: &AnyObject, _cmd: Sel, _app: &AnyObject, urls: &AnyObject) {
        // SAFETY: AppKit passes an NSArray of NSURL, and each message below
        // is sent with the types that class declares for it.
        unsafe {
            let count: usize = msg_send![urls, count];
            for at in 0..count.min(super::MOST) {
                let url: *mut AnyObject = msg_send![urls, objectAtIndex: at];
                let text: *mut AnyObject = msg_send![url, absoluteString];
                if text.is_null() {
                    continue;
                }
                let utf8: *const c_char = msg_send![text, UTF8String];
                if !utf8.is_null() {
                    super::opened(CStr::from_ptr(utf8).to_string_lossy().into_owned());
                }
            }
        }
    }

    pub(super) fn install() {
        // winit's delegate class, by the name winit 0.29 registers it under.
        // If a later winit names it otherwise this finds nothing and links
        // stop arriving: `tools/local-ci/check-open-handler.sh` catches that.
        let Some(class) = AnyClass::get("WinitApplicationDelegate") else {
            return;
        };
        let method: extern "C" fn(&AnyObject, Sel, &AnyObject, &AnyObject) = open_urls;
        // SAFETY: the class exists; the method is added once, with the
        // signature its type string gives ("v@:@@": nothing returned; self,
        // the selector and two objects).
        unsafe {
            let added = ffi::class_addMethod(
                class as *const AnyClass as *mut ffi::objc_class,
                sel!(application:openURLs:).as_ptr(),
                Some(std::mem::transmute::<
                    extern "C" fn(&AnyObject, Sel, &AnyObject, &AnyObject),
                    unsafe extern "C" fn(),
                >(method)),
                c"v@:@@".as_ptr(),
            );
            if added == ffi::NO {
                tracing::warn!("macOS's requests to open a link or file can't be taken");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn addresses_arrive_in_order_and_an_overlong_one_is_dropped() {
        opened("magnet:?xt=urn:btih:first".to_string());
        opened("x".repeat(LONGEST + 1));
        opened("file:///tmp/second.torrent".to_string());
        assert_eq!(next().await, "magnet:?xt=urn:btih:first");
        assert_eq!(next().await, "file:///tmp/second.torrent");
        // Without a window there is no delegate class, and this is a no-op.
        listen();
    }
}
