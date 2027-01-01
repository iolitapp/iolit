//! Interactive Windows recovery. Neither the helper path nor its arguments
//! come from the webview. No privileged daemon or router command is exposed.
use std::{
    ffi::OsString,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        io::{FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    ptr::null_mut,
};
use windows_sys::{
    Win32::{
        Foundation::{ERROR_CANCELLED, HWND, WAIT_OBJECT_0},
        System::{
            Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
            Threading::{GetExitCodeProcess, WaitForSingleObject},
        },
        UI::{
            Shell::{
                CSIDL_PROGRAM_FILES, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC,
                SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, SHGetFolderPathW, ShellExecuteExW,
            },
            WindowsAndMessaging::{
                IDYES, MB_DEFBUTTON2, MB_ICONWARNING, MB_YESNO, MessageBoxW, SW_HIDE,
            },
        },
    },
    w,
};

use super::{ApiResult, msg};

const REINSTALL: &str =
    "Не найден модуль сброса WinDivert. Установите Iolit заново поверх текущей версии.";

fn helper(program_files: &Path, exe: &Path) -> Option<PathBuf> {
    let dir = exe.parent()?;
    ["Iolit", "Zapret Desktop"]
        .into_iter()
        .map(|name| program_files.join(name))
        .find(|path| path.as_os_str().eq_ignore_ascii_case(dir.as_os_str()))
        .map(|path| path.join("uninstall.exe"))
}

pub fn reset(owner: isize) -> ApiResult<bool> {
    // ShellExecuteEx may use COM. Balance both S_OK and S_FALSE on this worker.
    if unsafe { CoInitializeEx(null_mut(), COINIT_APARTMENTTHREADED as u32) } < 0 {
        return Err("Не удалось запустить диалог Windows. Перезапустите Iolit.".into());
    }
    let result = run(owner as HWND);
    unsafe { CoUninitialize() };
    result
}

fn run(owner: HWND) -> ApiResult<bool> {
    let mut folder = [0u16; 260];
    if unsafe {
        SHGetFolderPathW(
            null_mut(),
            CSIDL_PROGRAM_FILES as i32,
            null_mut(),
            0,
            folder.as_mut_ptr(),
        )
    } != 0
    {
        return Err(REINSTALL.into());
    }
    let end = folder
        .iter()
        .position(|&c| c == 0)
        .filter(|&i| i > 0)
        .ok_or(REINSTALL)?;
    let root = PathBuf::from(OsString::from_wide(&folder[..end]));
    let exe = helper(&root, &std::env::current_exe().map_err(msg)?)
        .filter(|file| file.is_file())
        .ok_or(REINSTALL)?;
    let path: Vec<_> = exe.as_os_str().encode_wide().chain([0]).collect();
    let dir: Vec<_> = exe
        .parent()
        .ok_or(REINSTALL)?
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect();

    let answer = unsafe {
        MessageBoxW(
            owner,
            w!(
                "Закройте другие программы обхода. Сброс завершит все процессы winws и winws2, в том числе запущенные другими программами, и удалит службы WinDivert и WinDivert14.\n\nWindows запросит разрешение на запуск uninstall.exe. Iolit останется установлен. При следующем включении обхода драйвер зарегистрируется заново.\n\nПродолжить?"
            ),
            w!("Iolit — сбросить WinDivert?"),
            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
        )
    };
    if answer != IDYES {
        return Ok(false);
    }
    // Keep both UTF-16 buffers alive until ShellExecuteExW returns.
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        hwnd: owner,
        lpVerb: w!("runas"),
        lpFile: path.as_ptr(),
        lpParameters: w!("--stop-windivert --quiet"),
        lpDirectory: dir.as_ptr(),
        nShow: SW_HIDE,
        ..unsafe { std::mem::zeroed() }
    };
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() == Some(ERROR_CANCELLED as i32) {
            return Ok(false);
        }
        return Err(format!("Не удалось запустить сброс WinDivert. {error}"));
    }
    if info.hProcess.is_null() {
        return Err("Не удалось проверить результат сброса WinDivert.".into());
    }
    // SEE_MASK_NOCLOSEPROCESS transfers ownership of this handle to us.
    let _process = unsafe { OwnedHandle::from_raw_handle(info.hProcess) };
    let mut code = 0;
    if unsafe { WaitForSingleObject(info.hProcess, 90_000) } != WAIT_OBJECT_0
        || unsafe { GetExitCodeProcess(info.hProcess, &mut code) } == 0
    {
        return Err(
            "Не удалось дождаться результата сброса. Проверьте систему в «Подробностях».".into(),
        );
    }
    if code != 0 {
        return Err("Не удалось сбросить WinDivert. Закройте другие программы обхода или перезагрузите компьютер и повторите попытку.".into());
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_installed_copies_can_request_elevation() {
        let root = Path::new(r"C:\Program Files");
        for name in ["Iolit", "Zapret Desktop"] {
            let dir = root.join(name);
            assert_eq!(
                helper(root, &dir.join("zapret-desktop.exe")),
                Some(dir.join("uninstall.exe"))
            );
        }
        assert_eq!(
            helper(root, Path::new(r"C:\Downloads\Iolit\zapret-desktop.exe")),
            None
        );
        assert_eq!(
            helper(root, &root.join(r"Iolit test\zapret-desktop.exe")),
            None
        );
    }
}
