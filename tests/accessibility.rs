//! Opt-in UI Automation smoke test. Opens a temporary Orbit profile on the interactive desktop.

use std::process::{Child, Command};
use std::sync::mpsc::{Sender, channel};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowThreadProcessId, PostMessageW, WM_CHAR, WM_CLOSE, WM_KEYDOWN,
};
use windows::core::{BOOL, BSTR, Ref, implement};

#[implement(IUIAutomationEventHandler)]
struct LiveEvents(Sender<String>);

impl IUIAutomationEventHandler_Impl for LiveEvents_Impl {
    fn HandleAutomationEvent(
        &self,
        sender: Ref<IUIAutomationElement>,
        _: UIA_EVENT_ID,
    ) -> windows::core::Result<()> {
        let name = unsafe { sender.ok()?.CurrentName()? }.to_string();
        let _ = self.0.send(name);
        Ok(())
    }
}

struct Launcher(Child);
impl Drop for Launcher {
    fn drop(&mut self) {
        // A failed assertion must never leave the fixture running.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn wait<T>(description: &str, mut check: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(value) = check() {
            return value;
        }
        assert!(
            start.elapsed() < Duration::from_secs(8),
            "timed out waiting for {description}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

unsafe extern "system" fn find_process_window(hwnd: HWND, lp: LPARAM) -> BOOL {
    let state = unsafe { &mut *(lp.0 as *mut (u32, HWND)) };
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if state.0 == pid
        && unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindowVisible(hwnd).as_bool() }
    {
        state.1 = hwnd;
        return false.into();
    }
    true.into()
}

#[test]
#[ignore = "opens a launcher and invokes a fixture on the interactive Windows desktop"]
fn search_and_launch_through_windows_ui_automation() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    let profile = dir.join("profile");
    let exe = env!("CARGO_BIN_EXE_orbit");
    let mut add = Command::new(exe);
    add.env("ORBIT_CONFIG_DIR", &profile).arg("--add");
    for name in ["Orbit Alpha", "Orbit Beta"] {
        let script = dir.join(format!("{name}.cmd"));
        std::fs::write(
            &script,
            format!("@echo off\r\necho launched>\"%~dp0{name}.marker\"\r\n"),
        )?;
        add.arg(script);
    }
    assert!(add.status()?.success());
    let mut launcher = Launcher(
        Command::new(exe)
            .env("ORBIT_CONFIG_DIR", &profile)
            .spawn()?,
    );
    let pid = launcher.0.id();
    let hwnd = wait("profile window", || {
        let mut state = (pid, HWND::default());
        unsafe {
            let _ = EnumWindows(
                Some(find_process_window),
                LPARAM(&mut state as *mut _ as isize),
            );
        }
        (!state.1.is_invalid()).then_some(state.1)
    });
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let ui: IUIAutomation = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
        let by_name = |name: &str| {
            let root = ui.ElementFromHandle(hwnd).ok()?;
            let condition = ui
                .CreatePropertyCondition(UIA_NamePropertyId, &VARIANT::from(BSTR::from(name)))
                .ok()?;
            root.FindFirst(TreeScope_Descendants, &condition).ok()
        };
        let open = wait("launcher button", || by_name("Open Orbit launcher"));
        assert_eq!(open.CurrentControlType()?, UIA_ButtonControlTypeId);
        open.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)?
            .Invoke()?;
        let edit = wait("search edit", || by_name("Search shortcuts"));
        assert_eq!(edit.CurrentControlType()?, UIA_EditControlTypeId);
        edit.SetFocus()?;
        wait("keyboard focus on search", || {
            edit.CurrentHasKeyboardFocus().ok()?.as_bool().then_some(())
        });
        let value: IUIAutomationValuePattern = edit.GetCurrentPatternAs(UIA_ValuePatternId)?;
        let text: IUIAutomationTextPattern = edit.GetCurrentPatternAs(UIA_TextPatternId)?;
        let root = ui.ElementFromHandle(hwnd)?;
        let (send, events) = channel();
        let handler: IUIAutomationEventHandler = LiveEvents(send).into();
        ui.AddAutomationEventHandler(
            UIA_LiveRegionChangedEventId,
            &root,
            TreeScope_Subtree,
            None,
            &handler,
        )?;
        let announced =
            |name: &str| wait(name, || events.try_iter().find(|message| message == name));
        value.SetValue(&BSTR::from("unmatched"))?;
        announced("No results");
        value.SetValue(&BSTR::from(""))?;
        wait("cleared query", || {
            value.CurrentValue().ok()?.is_empty().then_some(())
        });
        for c in "Orbit".chars() {
            PostMessageW(Some(hwnd), WM_CHAR, WPARAM(c as usize), LPARAM(0))?;
        }
        announced("Orbit Alpha selected, 1 of 2");
        assert_eq!(text.DocumentRange()?.GetText(-1)?.to_string(), "Orbit");
        PostMessageW(Some(hwnd), WM_KEYDOWN, WPARAM(0x28), LPARAM(0))?;
        announced("Orbit Beta selected, 2 of 2");
        assert!(edit.CurrentHasKeyboardFocus()?.as_bool());
        assert!(
            by_name("Orbit Beta")
                .unwrap()
                .GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
                .is_ok()
        );
        PostMessageW(Some(hwnd), WM_KEYDOWN, WPARAM(0x0D), LPARAM(0))?;
        wait("selected shortcut launch", || {
            dir.join("Orbit Beta.marker").exists().then_some(())
        });
        assert!(!dir.join("Orbit Alpha.marker").exists());
        ui.RemoveAutomationEventHandler(UIA_LiveRegionChangedEventId, &root, &handler)?;
        PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        wait("clean shutdown", || launcher.0.try_wait().ok().flatten());
    }
    Ok(())
}
