//! Puts finished files on the clipboard, so that they can be pasted into a chat or a folder.

use std::path::PathBuf;

/// The error is a fixed text without any path.
#[cfg(windows)]
pub fn copy_files(owner: isize, files: &[PathBuf]) -> Result<(), &'static str> {
    use std::ffi::c_void;
    use std::thread;
    use std::time::{Duration, Instant};

    use windows::Win32::Foundation::{GlobalFree, HANDLE, HWND};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};

    const CF_HDROP: u32 = 15;
    const PATIENCE: Duration = Duration::from_millis(500);

    struct Open;
    impl Drop for Open {
        fn drop(&mut self) {
            let _ = unsafe { CloseClipboard() };
        }
    }

    let data = file_list(files);
    let deadline = Instant::now() + PATIENCE;
    // Without a window, the clipboard has no owner after it is emptied and takes no data.
    while unsafe { OpenClipboard(Some(HWND(owner as *mut c_void))) }.is_err() {
        if Instant::now() >= deadline {
            return Err("clipboard is in use by another program");
        }
        thread::sleep(Duration::from_millis(10));
    }
    let _open = Open;

    // SAFETY: the memory has room for `data`, and nothing else knows it before it is handed over.
    // The system owns it from then on, but only if that succeeds.
    unsafe {
        let memory =
            GlobalAlloc(GMEM_MOVEABLE, data.len()).map_err(|_| "out of memory for clipboard")?;
        let target = GlobalLock(memory).cast::<u8>();
        if target.is_null() {
            let _ = GlobalFree(Some(memory));
            return Err("out of memory for clipboard");
        }
        std::ptr::copy_nonoverlapping(data.as_ptr(), target, data.len());
        let _ = GlobalUnlock(memory);
        let is_set =
            EmptyClipboard().is_ok() && SetClipboardData(CF_HDROP, Some(HANDLE(memory.0))).is_ok();
        if !is_set {
            let _ = GlobalFree(Some(memory));
            return Err("clipboard did not take the files");
        }
    }
    Ok(())
}

/// A `DROPFILES` header, then every path with a zero at its end, then one more zero.
#[cfg(windows)]
fn file_list(files: &[PathBuf]) -> Vec<u8> {
    use std::os::windows::ffi::OsStrExt;

    const HEADER_BYTES: u32 = 20;

    let mut data = HEADER_BYTES.to_le_bytes().to_vec();
    data.extend([0; 12]); // Where the files were dropped. Has no meaning here.
    data.extend(1u32.to_le_bytes()); // The paths are UTF-16.
    for file in files {
        for unit in file.as_os_str().encode_wide().chain([0]) {
            data.extend(unit.to_le_bytes());
        }
    }
    data.extend(0u16.to_le_bytes());
    data
}

/// The error is a fixed text without any path.
#[cfg(target_os = "macos")]
pub fn copy_files(files: &[PathBuf]) -> Result<(), &'static str> {
    use objc2_app_kit::NSPasteboard;
    use objc2_foundation::{NSArray, NSString};

    let names: Vec<_> = files
        .iter()
        .filter_map(|file| file.to_str())
        .map(NSString::from_str)
        .collect();
    let names = NSArray::from_retained_slice(&names);
    let pasteboard = NSPasteboard::generalPasteboard();
    pasteboard.clearContents();
    // The only type that takes several files as one list. The system offers them as file URLs too.
    #[allow(deprecated)]
    // SAFETY: this type is documented to hold an array of path strings.
    let is_set =
        unsafe { pasteboard.setPropertyList_forType(&names, objc2_app_kit::NSFilenamesPboardType) };
    if is_set {
        Ok(())
    } else {
        Err("clipboard did not take the files")
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn file_lists() {
        let data = file_list(&[PathBuf::from("C:\\가.mp4"), PathBuf::from("D:\\b.mp4")]);
        assert_eq!(data[..4], 20u32.to_le_bytes());
        assert_eq!(data[4..16], [0; 12]);
        assert_eq!(data[16..20], 1u32.to_le_bytes());
        let units: Vec<_> = data[20..]
            .chunks(2)
            .map(|unit| u16::from_le_bytes([unit[0], unit[1]]))
            .collect();
        let text = String::from_utf16(&units).unwrap();
        assert_eq!(text, "C:\\가.mp4\0D:\\b.mp4\0\0");
    }
}
