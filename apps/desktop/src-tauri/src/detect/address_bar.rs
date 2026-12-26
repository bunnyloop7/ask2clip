use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, HWND};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation8, IUIAutomation2, IUIAutomationCacheRequest, IUIAutomationElement,
    IUIAutomationTreeWalker, IUIAutomationValuePattern, UIA_AutomationIdPropertyId,
    UIA_CONTROLTYPE_ID, UIA_ClassNamePropertyId, UIA_ControlTypePropertyId,
    UIA_DocumentControlTypeId, UIA_EditControlTypeId, UIA_TabControlTypeId, UIA_ValuePatternId,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GW_HWNDNEXT, GWL_EXSTYLE, GetTopWindow, GetWindow, GetWindowLongPtrW, GetWindowThreadProcessId,
    IsIconic, IsWindowVisible, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
};
use windows::core::PWSTR;

const READ_LIMIT: Duration = Duration::from_millis(500);
const RETRY_DELAY: Duration = Duration::from_millis(30);
const CALL_LIMIT_MS: u32 = 400;
const MAX_NODES: usize = 600;
const MAX_WINDOWS: usize = 2000;

const BROWSERS: &[&str] = &[
    "chrome.exe",
    "msedge.exe",
    "firefox.exe",
    "brave.exe",
    "vivaldi.exe",
    "opera.exe",
    "whale.exe",
];

static READING: AtomicBool = AtomicBool::new(false);

struct Reading;

impl Drop for Reading {
    fn drop(&mut self) {
        READING.store(false, Ordering::Release);
    }
}

pub fn read() -> Option<String> {
    let deadline = Instant::now() + READ_LIMIT;
    let window = active_browser_window()?.0 as usize;
    if READING.swap(true, Ordering::AcqRel) {
        return None;
    }
    let reading = Reading;
    let (tx, rx) = mpsc::channel();
    thread::Builder::new()
        .name("address-bar".into())
        .spawn(move || {
            let _reading = reading;
            let _ = tx.send(read_window(HWND(window as _), deadline));
        })
        .ok()?;
    rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .ok()
        .flatten()
}

fn active_browser_window() -> Option<HWND> {
    let mut next = unsafe { GetTopWindow(None) }.ok();
    for _ in 0..MAX_WINDOWS {
        let window = next?;
        if is_app_window(window) {
            let mut pid = 0u32;
            unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
            if pid != std::process::id() {
                return process_name(pid)
                    .is_some_and(|name| is_browser(&name))
                    .then_some(window);
            }
        }
        next = unsafe { GetWindow(window, GW_HWNDNEXT) }.ok();
    }
    None
}

fn is_app_window(window: HWND) -> bool {
    if !unsafe { IsWindowVisible(window) }.as_bool() || unsafe { IsIconic(window) }.as_bool() {
        return false;
    }
    let style = unsafe { GetWindowLongPtrW(window, GWL_EXSTYLE) } as u32;
    if style & (WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE).0 != 0 {
        return false;
    }
    let mut cloaked = 0u32;
    let known = unsafe {
        DwmGetWindowAttribute(
            window,
            DWMWA_CLOAKED,
            (&raw mut cloaked).cast(),
            size_of::<u32>() as u32,
        )
    };
    known.is_err() || cloaked == 0
}

fn process_name(pid: u32) -> Option<String> {
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    let named = unsafe {
        QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
    };
    let _ = unsafe { CloseHandle(process) };
    named.ok()?;
    let path = String::from_utf16_lossy(&buf[..len as usize]);
    Path::new(&path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
}

fn is_browser(name: &str) -> bool {
    BROWSERS
        .iter()
        .any(|browser| name.eq_ignore_ascii_case(browser))
}

fn is_address_bar(kind: UIA_CONTROLTYPE_ID, class: &str, id: &str) -> bool {
    kind == UIA_EditControlTypeId && (class == "OmniboxViewViews" || id == "urlbar-input")
}

fn read_window(window: HWND, deadline: Instant) -> Option<String> {
    struct Com;
    impl Drop for Com {
        fn drop(&mut self) {
            unsafe { CoUninitialize() };
        }
    }

    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
        .ok()
        .ok()?;
    let _com = Com;
    let finder = Finder::new()?;
    loop {
        if let Some(value) = finder.address_of(window, deadline) {
            return Some(value).filter(|value| !value.is_empty());
        }
        if Instant::now() + RETRY_DELAY >= deadline {
            return None;
        }
        thread::sleep(RETRY_DELAY);
    }
}

struct Finder {
    automation: IUIAutomation2,
    walker: IUIAutomationTreeWalker,
    cache: IUIAutomationCacheRequest,
}

impl Finder {
    fn new() -> Option<Self> {
        unsafe {
            let automation: IUIAutomation2 =
                CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).ok()?;
            automation.SetConnectionTimeout(CALL_LIMIT_MS).ok()?;
            automation.SetTransactionTimeout(CALL_LIMIT_MS).ok()?;
            let walker = automation.ControlViewWalker().ok()?;
            let cache = automation.CreateCacheRequest().ok()?;
            for property in [
                UIA_ControlTypePropertyId,
                UIA_ClassNamePropertyId,
                UIA_AutomationIdPropertyId,
            ] {
                cache.AddProperty(property).ok()?;
            }
            Some(Self {
                automation,
                walker,
                cache,
            })
        }
    }

    fn address_of(&self, window: HWND, deadline: Instant) -> Option<String> {
        let root = unsafe {
            self.automation
                .ElementFromHandleBuildCache(window, &self.cache)
        }
        .ok()?;
        let mut pending = vec![root];
        let mut seen = 0;
        while let Some(element) = pending.pop() {
            seen += 1;
            if seen > MAX_NODES || Instant::now() >= deadline {
                return None;
            }
            let kind = unsafe { element.CachedControlType() }.unwrap_or_default();
            let class = unsafe { element.CachedClassName() }.unwrap_or_default();
            let id = unsafe { element.CachedAutomationId() }.unwrap_or_default();
            if is_address_bar(
                kind,
                &String::from_utf16_lossy(&class),
                &String::from_utf16_lossy(&id),
            ) {
                return value_of(&element);
            }
            if seen > 1
                && let Some(sibling) = self.next_sibling(&element)
            {
                pending.push(sibling);
            }
            if kind != UIA_DocumentControlTypeId
                && kind != UIA_TabControlTypeId
                && let Some(child) = self.first_child(&element)
            {
                pending.push(child);
            }
        }
        None
    }

    fn first_child(&self, element: &IUIAutomationElement) -> Option<IUIAutomationElement> {
        unsafe {
            self.walker
                .GetFirstChildElementBuildCache(element, &self.cache)
        }
        .ok()
    }

    fn next_sibling(&self, element: &IUIAutomationElement) -> Option<IUIAutomationElement> {
        unsafe {
            self.walker
                .GetNextSiblingElementBuildCache(element, &self.cache)
        }
        .ok()
    }
}

fn value_of(element: &IUIAutomationElement) -> Option<String> {
    let pattern: IUIAutomationValuePattern =
        unsafe { element.GetCurrentPatternAs(UIA_ValuePatternId) }.ok()?;
    unsafe { pattern.CurrentValue() }
        .ok()
        .map(|value| String::from_utf16_lossy(&value))
}

#[cfg(test)]
mod tests {
    use ask2clip_core::source::{UrlInputOrigin, normalize_url};

    use super::*;

    #[test]
    fn only_listed_browser_processes_are_read() {
        assert!(is_browser("chrome.exe"));
        assert!(is_browser("MSEDGE.EXE"));
        assert!(!is_browser("Code.exe"));
        assert!(!is_browser("chrome.exe.bak"));
        assert!(!is_browser("ask2clip-desktop.exe"));
    }

    #[test]
    fn only_the_address_bar_edit_control_matches() {
        assert!(is_address_bar(
            UIA_EditControlTypeId,
            "OmniboxViewViews",
            "view_1012"
        ));
        assert!(is_address_bar(UIA_EditControlTypeId, "", "urlbar-input"));
        assert!(!is_address_bar(UIA_EditControlTypeId, "Textfield", ""));
        assert!(!is_address_bar(
            UIA_DocumentControlTypeId,
            "OmniboxViewViews",
            "urlbar-input"
        ));
    }

    #[test]
    #[ignore = "needs a supported video open in the front browser window"]
    fn reads_the_front_browser_address() {
        let mut times: Vec<u128> = (0..20)
            .map(|_| {
                let start = Instant::now();
                let raw = read().expect("no address was read");
                assert!(normalize_url(&raw, UrlInputOrigin::AddressBar).is_ok());
                start.elapsed().as_millis()
            })
            .collect();
        times.sort_unstable();
        println!("address bar ms: {times:?}");
    }
}
