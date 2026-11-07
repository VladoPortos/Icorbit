//! Launching through the shell. Only a successful `ShellExecuteExW` counts as a launch.

use std::path::{Path, PathBuf};

use windows::Win32::Foundation::GetLastError;
use windows::Win32::System::Diagnostics::Debug::{
    FORMAT_MESSAGE_FROM_SYSTEM, FORMAT_MESSAGE_IGNORE_INSERTS, FormatMessageW,
};
use windows::Win32::UI::Shell::{
    SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, PCWSTR, PWSTR};

use crate::model::item::Target;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchSpec {
    pub file: String,
    pub params: Option<String>,
    pub dir: Option<PathBuf>,
}

impl LaunchSpec {
    /// Shortcuts launch through Orbit's managed copy so arguments, working directory, run-as and
    /// window settings stored in the `.lnk` all apply.
    pub fn for_target(t: &Target, store_dir: &Path) -> LaunchSpec {
        let file = match t {
            Target::Shortcut { managed_path, .. } => {
                store_dir.join(managed_path).to_string_lossy().into_owned()
            }
            Target::Url { url, .. } => url.clone(),
            Target::Path { path } => path.to_string_lossy().into_owned(),
        };
        // Like Explorer: a file starts in its own folder (portable tools rely on it).
        let dir = match t {
            Target::Path { path } if path.is_file() => path.parent().map(Path::to_path_buf),
            _ => None,
        };
        LaunchSpec {
            file,
            params: None,
            dir,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchError {
    pub code: u32,
    pub message: String,
}

fn system_message(code: u32) -> String {
    let mut buf = [0u16; 512];
    // SAFETY: writes at most buf.len() UTF-16 units into our buffer.
    let n = unsafe {
        FormatMessageW(
            FORMAT_MESSAGE_FROM_SYSTEM | FORMAT_MESSAGE_IGNORE_INSERTS,
            None,
            code,
            0,
            PWSTR(buf.as_mut_ptr()),
            buf.len() as u32,
            None,
        )
    } as usize;
    let msg = String::from_utf16_lossy(&buf[..n.min(buf.len())])
        .trim()
        .to_string();
    if msg.is_empty() {
        format!("Windows error {code}")
    } else {
        msg
    }
}

pub fn launch(spec: &LaunchSpec) -> Result<(), LaunchError> {
    let file = HSTRING::from(spec.file.as_str());
    let params = spec.params.as_deref().map(HSTRING::from);
    let dir = spec.dir.as_deref().map(HSTRING::from);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: params
            .as_ref()
            .map_or(PCWSTR::null(), |p| PCWSTR(p.as_ptr())),
        lpDirectory: dir.as_ref().map_or(PCWSTR::null(), |d| PCWSTR(d.as_ptr())),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: `info` and the strings it points to outlive the call.
    match unsafe { ShellExecuteExW(&mut info) } {
        Ok(()) => Ok(()),
        Err(e) => {
            // SAFETY: trivially safe thread-local read.
            let last = unsafe { GetLastError() }.0;
            let code = if last != 0 {
                last
            } else {
                (e.code().0 as u32) & 0xFFFF
            };
            Err(LaunchError {
                code,
                message: system_message(code),
            })
        }
    }
}
