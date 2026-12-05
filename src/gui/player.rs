//! A film played in a window of Rustloader's own: AVKit's player view on an
//! address of the stream server, while the torrent it belongs to is still
//! downloading.
//!
//! The window is AppKit's, not Iced's: it has the system's controls (play,
//! pause, the timeline, volume) and the window's own full screen, and
//! Rustloader only opens it, reads how playback is going, and closes it. It plays what AVFoundation
//! reads (`stream::plays_in_quicktime`); nothing is converted. macOS only:
//! elsewhere, and off the main thread, [`Player::open`] says no and the
//! caller hands the address to another app.

/// How playback is going, as read from the player.
#[derive(Debug, Clone, PartialEq)]
pub enum Phase {
    /// Nothing is known about the film yet.
    Loading,
    Playing,
    /// The player wants to play and has no data: the download is behind.
    Waiting,
    Paused,
    /// The player gave up, with the system's words for why.
    Failed(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlayerState {
    pub phase: Phase,
    /// Seconds from the start of the film.
    pub position: f64,
    /// Seconds, once the film's header has been read.
    pub duration: Option<f64>,
    /// A frame of the film is on screen.
    pub showing: bool,
    /// False once the user closed the window.
    pub open: bool,
}

#[cfg(target_os = "macos")]
pub use macos::Player;

#[cfg(not(target_os = "macos"))]
pub struct Player;

#[cfg(not(target_os = "macos"))]
impl Player {
    pub fn open(_address: &str, _title: &str) -> Result<Self, String> {
        Err("Rustloader has no player of its own on this system".to_string())
    }
    pub fn state(&self) -> PlayerState {
        PlayerState {
            phase: Phase::Loading,
            position: 0.0,
            duration: None,
            showing: false,
            open: false,
        }
    }
    pub fn seek(&self, _seconds: f64) {}
    pub fn set_title(&self, _title: &str) {}
    pub fn window_number(&self) -> isize {
        0
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::{Phase, PlayerState};
    use objc2::rc::Id;
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2::{msg_send, msg_send_id, Encode, Encoding};
    use std::ffi::{c_char, CStr, CString};

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Point {
        x: f64,
        y: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Size {
        width: f64,
        height: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Rect {
        origin: Point,
        size: Size,
    }
    /// Core Media's `CMTime`.
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Time {
        value: i64,
        timescale: i32,
        flags: u32,
        epoch: i64,
    }
    // SAFETY: each is `repr(C)` with the fields, and under the name, of the
    // C type the frameworks' methods are declared with (64-bit macOS).
    unsafe impl Encode for Point {
        const ENCODING: Encoding = Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]);
    }
    unsafe impl Encode for Size {
        const ENCODING: Encoding = Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING]);
    }
    unsafe impl Encode for Rect {
        const ENCODING: Encoding = Encoding::Struct("CGRect", &[Point::ENCODING, Size::ENCODING]);
    }
    unsafe impl Encode for Time {
        const ENCODING: Encoding = Encoding::Struct(
            "?",
            &[i64::ENCODING, i32::ENCODING, u32::ENCODING, i64::ENCODING],
        );
    }

    #[link(name = "AVKit", kind = "framework")]
    extern "C" {}
    #[link(name = "AVFoundation", kind = "framework")]
    extern "C" {}
    #[link(name = "CoreMedia", kind = "framework")]
    extern "C" {
        fn CMTimeGetSeconds(time: Time) -> f64;
        fn CMTimeMakeWithSeconds(seconds: f64, preferred_timescale: i32) -> Time;
    }

    /// The window's size when it opens, in points; the user can resize it.
    const OPENS_AT: Size = Size {
        width: 960.0,
        height: 540.0,
    };
    const SMALLEST: Size = Size {
        width: 320.0,
        height: 180.0,
    };
    // NSWindowStyleMask: titled, closable, miniaturizable, resizable.
    const STYLE: usize = 1 | 2 | 4 | 8;
    // NSBackingStoreBuffered.
    const BUFFERED: usize = 2;
    // NSWindowCollectionBehaviorFullScreenPrimary.
    const FULL_SCREEN: usize = 1 << 7;

    fn class(name: &str) -> Result<&'static AnyClass, String> {
        AnyClass::get(name).ok_or_else(|| format!("macOS has no {name} here"))
    }

    /// `text` as an `NSString`; `None` if it holds a NUL.
    fn string(text: &str) -> Option<Id<AnyObject>> {
        let text = CString::new(text).ok()?;
        // SAFETY: `stringWithUTF8String:` copies a NUL-terminated UTF-8
        // string, which `text` is for the length of the call.
        unsafe { msg_send_id![AnyClass::get("NSString")?, stringWithUTF8String: text.as_ptr()] }
    }

    /// An `NSString`'s text.
    ///
    /// # Safety
    /// `text` is null or points to an `NSString`.
    unsafe fn text(text: *mut AnyObject) -> Option<String> {
        if text.is_null() {
            return None;
        }
        let utf8: *const c_char = msg_send![text, UTF8String];
        (!utf8.is_null()).then(|| CStr::from_ptr(utf8).to_string_lossy().into_owned())
    }

    /// A film playing in its own window. Dropping it stops the film and
    /// closes the window. Lives on the main thread, like all of AppKit.
    pub struct Player {
        window: Id<AnyObject>,
        view: Id<AnyObject>,
        player: Id<AnyObject>,
    }

    impl Player {
        /// Open a window titled `title` and start playing `address`.
        pub fn open(address: &str, title: &str) -> Result<Self, String> {
            let no = |what: &str| format!("Rustloader's player couldn't start: {what}");
            // SAFETY: every message below is sent on the main thread (checked
            // first), to the class or object the selector belongs to, with
            // the argument and return types AppKit, AVKit and AVFoundation
            // declare for it; a debug build checks each against the runtime.
            unsafe {
                let main: bool = msg_send![class("NSThread")?, isMainThread];
                if !main {
                    return Err(no("not on the main thread"));
                }
                let address = string(address).ok_or_else(|| no("the address"))?;
                let url: Option<Id<AnyObject>> =
                    msg_send_id![class("NSURL")?, URLWithString: &*address];
                let url = url.ok_or_else(|| no("the address"))?;
                let player: Option<Id<AnyObject>> =
                    msg_send_id![class("AVPlayer")?, playerWithURL: &*url];
                let player = player.ok_or_else(|| no("no player"))?;

                let frame = Rect {
                    origin: Point { x: 0.0, y: 0.0 },
                    size: OPENS_AT,
                };
                let view: Option<Id<AnyObject>> = msg_send_id![
                    msg_send_id![class("AVPlayerView")?, alloc],
                    initWithFrame: frame
                ];
                let view = view.ok_or_else(|| no("no view"))?;
                let _: () = msg_send![&view, setPlayer: &*player];

                let window: Option<Id<AnyObject>> = msg_send_id![
                    msg_send_id![class("NSWindow")?, alloc],
                    initWithContentRect: frame,
                    styleMask: STYLE,
                    backing: BUFFERED,
                    defer: false
                ];
                let window = window.ok_or_else(|| no("no window"))?;
                // This struct holds the window: a close must not free it.
                let _: () = msg_send![&window, setReleasedWhenClosed: false];
                // Full screen is the window's own (its green button). The
                // player view's button for it is left off: that one moves
                // the film to a window of AVKit's.
                let _: () = msg_send![&window, setCollectionBehavior: FULL_SCREEN];
                let _: () = msg_send![&window, setContentMinSize: SMALLEST];
                let _: () = msg_send![&window, setContentView: &*view];
                let _: () = msg_send![&window, center];
                let made = Self {
                    window,
                    view,
                    player,
                };
                made.set_title(title);
                let nobody: *const AnyObject = std::ptr::null();
                let _: () = msg_send![&made.window, makeKeyAndOrderFront: nobody];
                let _: () = msg_send![&made.player, play];
                Ok(made)
            }
        }

        pub fn set_title(&self, title: &str) {
            if let Some(title) = string(title) {
                // SAFETY: `setTitle:` takes an NSString; main thread as above.
                unsafe {
                    let _: () = msg_send![&self.window, setTitle: &*title];
                }
            }
        }

        pub fn state(&self) -> PlayerState {
            // SAFETY: as in `open`; the objects are alive while `self` is.
            unsafe {
                // Closed is out of sight for no other reason: a window in
                // the Dock, or of a hidden app, is out of sight and open.
                let visible: bool = msg_send![&self.window, isVisible];
                let in_dock: bool = msg_send![&self.window, isMiniaturized];
                let hidden = match AnyClass::get("NSApplication") {
                    Some(application) => {
                        let app: *mut AnyObject = msg_send![application, sharedApplication];
                        !app.is_null() && msg_send![app, isHidden]
                    }
                    None => false,
                };
                let open = visible || in_dock || hidden;
                let showing: bool = msg_send![&self.view, isReadyForDisplay];
                let now: Time = msg_send![&self.player, currentTime];
                let item: *mut AnyObject = msg_send![&self.player, currentItem];
                let mut duration = None;
                let mut failed = None;
                // AVPlayerItemStatus: 0 unknown, 1 ready to play, 2 failed.
                let mut item_status = 0isize;
                if !item.is_null() {
                    item_status = msg_send![item, status];
                    let length: Time = msg_send![item, duration];
                    let seconds = CMTimeGetSeconds(length);
                    duration = (seconds.is_finite() && seconds > 0.0).then_some(seconds);
                    if item_status == 2 {
                        let error: *mut AnyObject = msg_send![item, error];
                        let why: *mut AnyObject = if error.is_null() {
                            std::ptr::null_mut()
                        } else {
                            msg_send![error, localizedDescription]
                        };
                        failed =
                            Some(text(why).unwrap_or_else(|| "the film can't be played".into()));
                    }
                }
                // AVPlayerTimeControlStatus: 0 paused, 1 waiting, 2 playing.
                let control: isize = msg_send![&self.player, timeControlStatus];
                let phase = match (failed, item_status, control) {
                    (Some(why), _, _) => Phase::Failed(why),
                    (None, 0, _) => Phase::Loading,
                    (None, _, 2) => Phase::Playing,
                    (None, _, 1) => Phase::Waiting,
                    (None, _, _) => Phase::Paused,
                };
                let position = CMTimeGetSeconds(now);
                PlayerState {
                    phase,
                    position: if position.is_finite() { position } else { 0.0 },
                    duration,
                    showing,
                    open,
                }
            }
        }

        /// The window's number in the window server: a check photographs
        /// the window by it.
        pub fn window_number(&self) -> isize {
            // SAFETY: `windowNumber` returns an NSInteger; as in `open`.
            unsafe { msg_send![&self.window, windowNumber] }
        }

        /// Jump to `seconds` from the start, as dragging the timeline does.
        pub fn seek(&self, seconds: f64) {
            // SAFETY: `seekToTime:` takes a CMTime by value; as in `open`.
            unsafe {
                let to = CMTimeMakeWithSeconds(seconds, 600);
                let _: () = msg_send![&self.player, seekToTime: to];
            }
        }
    }

    impl Drop for Player {
        fn drop(&mut self) {
            // SAFETY: as in `open`. The player lets go of the film (and its
            // connections) before the view and the window go.
            unsafe {
                let nobody: *const AnyObject = std::ptr::null();
                let _: () = msg_send![&self.player, pause];
                let _: () = msg_send![&self.player, replaceCurrentItemWithPlayerItem: nobody];
                let _: () = msg_send![&self.view, setPlayer: nobody];
                let _: () = msg_send![&self.window, close];
            }
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::Player;

    /// AppKit belongs to the main thread. Asked from another, the player
    /// says no, and the app hands the film to another player.
    #[test]
    fn off_the_main_thread_the_player_says_no() {
        let said = std::thread::spawn(|| Player::open("http://127.0.0.1:9/film.mp4", "Film").err())
            .join()
            .expect("the thread");
        assert!(said.is_some_and(|why| why.contains("main thread")));
    }
}
