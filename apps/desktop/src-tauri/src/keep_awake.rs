//! Keeps the idle timer from suspending the system while an export runs. The display may still
//! turn off. The system drops the request on its own if the app crashes.

/// Held until dropped, on the thread that took it: Windows ties the request to that thread.
pub struct KeepAwake {
    release: Option<Box<dyn FnOnce()>>,
}

impl KeepAwake {
    #[cfg(windows)]
    pub fn hold() -> Self {
        use windows::Win32::System::Power::{
            ES_CONTINUOUS, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
        };

        // SAFETY: takes flags only and changes nothing but the state of this thread.
        let previous = unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
        if previous.0 == 0 {
            tracing::warn!("the system may sleep during this export");
        }
        Self {
            release: Some(Box::new(|| {
                // SAFETY: as above.
                unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
            })),
        }
    }

    #[cfg(target_os = "macos")]
    pub fn hold() -> Self {
        use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString};

        let process = NSProcessInfo::processInfo();
        let activity = process.beginActivityWithOptions_reason(
            NSActivityOptions::IdleSystemSleepDisabled,
            &NSString::from_str("Exporting video"),
        );
        Self {
            release: Some(Box::new(move || {
                // SAFETY: `activity` is what `beginActivityWithOptions:reason:` returned, and it
                // is ended once.
                unsafe { process.endActivity(&activity) };
            })),
        }
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    pub fn hold() -> Self {
        Self { release: None }
    }
}

impl Drop for KeepAwake {
    fn drop(&mut self) {
        if let Some(release) = self.release.take() {
            release();
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use windows::Win32::System::Power::{
        ES_CONTINUOUS, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
    };

    use super::*;

    /// Setting the state is the only way to read it: the call returns the previous one.
    fn read_back() -> u32 {
        // SAFETY: takes flags only and changes nothing but the state of this test's thread.
        unsafe { SetThreadExecutionState(ES_CONTINUOUS) }.0
    }

    #[test]
    fn holds_the_system_awake_until_dropped() {
        let held = ES_CONTINUOUS.0 | ES_SYSTEM_REQUIRED.0;
        let guard = KeepAwake::hold();
        assert_eq!(read_back(), held);
        drop(guard);

        let guard = KeepAwake::hold();
        drop(guard);
        assert_eq!(read_back(), ES_CONTINUOUS.0);
    }

    #[test]
    fn a_panic_releases_it() {
        let result = std::panic::catch_unwind(|| {
            let _guard = KeepAwake::hold();
            panic!("job");
        });
        assert!(result.is_err());
        assert_eq!(read_back(), ES_CONTINUOUS.0);
    }
}
