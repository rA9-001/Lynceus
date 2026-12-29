//! Everything that belongs to the shell of Windows: menus, dialogs, the recycle bin and other
//! programs. A dialog runs on a thread of its own, so that an animation goes on behind it.

use crate::{
    decode::{self, Pixels},
    event::{Event, Post},
    loc::{Key, t},
};
use std::{
    ffi::OsString,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    sync::Arc,
    thread,
};
use windows::{
    Win32::{
        Foundation::*,
        System::Com::*,
        UI::{
            Shell::{Common::COMDLG_FILTERSPEC, *},
            WindowsAndMessaging::*,
        },
    },
    core::{HRESULT, HSTRING, PCWSTR, Result, w},
};

// ----------------------------------------------------------------------
//  Menus
// ----------------------------------------------------------------------

pub enum Entry<T> {
    Command {
        text: String,
        /// What to press instead.
        keys: String,
        enabled: bool,
        checked: bool,
        what: T,
    },
    Menu(&'static str, Vec<Entry<T>>),
    Line,
}

struct Menu(HMENU);

impl Drop for Menu {
    fn drop(&mut self) {
        let _ = unsafe { DestroyMenu(self.0) };
    }
}

/// The numbers of the entries are their places in `all`, counted from 1.
fn build<T: Copy>(entries: &[Entry<T>], all: &mut Vec<T>) -> Result<HMENU> {
    // A single "&" would underline the next letter.
    let label = |text: &str| HSTRING::from(text.replace('&', "&&"));
    unsafe {
        let menu = CreatePopupMenu()?;
        for entry in entries {
            match entry {
                Entry::Line => AppendMenuW(menu, MF_SEPARATOR, 0, None)?,
                Entry::Menu(text, entries) => {
                    let inner = build(entries, all)?;
                    AppendMenuW(menu, MF_POPUP, inner.0 as usize, &label(text))?;
                }
                Entry::Command {
                    text,
                    keys,
                    enabled,
                    checked,
                    what,
                } => {
                    all.push(*what);
                    let mut flags = MF_STRING;
                    if !enabled {
                        flags |= MF_GRAYED;
                    }
                    if *checked {
                        flags |= MF_CHECKED;
                    }
                    let text = match keys.is_empty() {
                        true => label(text),
                        false => label(&format!("{text}\t{keys}")),
                    };
                    AppendMenuW(menu, flags, all.len(), &text)?;
                }
            }
        }
        Ok(menu)
    }
}

/// Shows a menu and returns what was chosen.
pub fn menu<T: Copy>(window: HWND, at: POINT, entries: &[Entry<T>]) -> Option<T> {
    let mut all = Vec::new();
    let menu = Menu(build(entries, &mut all).ok()?);
    let flags = (TPM_RETURNCMD | TPM_RIGHTBUTTON).0;
    let chosen = unsafe { TrackPopupMenuEx(menu.0, flags, at.x, at.y, window, None) };
    all.get((chosen.0 as usize).checked_sub(1)?).copied()
}

// ----------------------------------------------------------------------
//  Dialogs
// ----------------------------------------------------------------------

/// Windows can be passed to other threads, although Rust does not know that.
#[derive(Clone, Copy)]
struct Owner(isize);

impl Owner {
    fn new(window: HWND) -> Self {
        Self(window.0 as isize)
    }

    fn window(self) -> HWND {
        HWND(self.0 as _)
    }
}

fn aside(work: impl FnOnce() + Send + 'static) {
    thread::spawn(|| {
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
        work();
    });
}

unsafe fn item(path: &Path) -> Result<IShellItem> {
    unsafe { SHCreateItemFromParsingName(&HSTRING::from(path), None::<&IBindCtx>) }
}

unsafe fn path_of(item: &IShellItem) -> Result<PathBuf> {
    unsafe {
        let name = item.GetDisplayName(SIGDN_FILESYSPATH)?;
        let path = OsString::from_wide(name.as_wide());
        CoTaskMemFree(Some(name.0.cast()));
        Ok(path.into())
    }
}

/// Asks for a picture to open.
pub fn ask_for_file(window: HWND, folder: Option<PathBuf>, post: Post) {
    let owner = Owner::new(window);
    aside(move || {
        let ask = || unsafe {
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            let endings = decode::OTHERS.iter().chain(decode::RAW);
            let patterns: Vec<String> = endings.map(|ending| format!("*.{ending}")).collect();
            let patterns = HSTRING::from(patterns.join(";"));
            let (pictures, files) = (
                HSTRING::from(t(Key::AllPictures)),
                HSTRING::from(t(Key::AllFiles)),
            );
            let filter = |name: &HSTRING, pattern: PCWSTR| COMDLG_FILTERSPEC {
                pszName: PCWSTR(name.as_ptr()),
                pszSpec: pattern,
            };
            dialog.SetFileTypes(&[
                filter(&pictures, PCWSTR(patterns.as_ptr())),
                filter(&files, w!("*.*")),
            ])?;
            if let Some(folder) = folder.and_then(|folder| item(&folder).ok()) {
                dialog.SetFolder(&folder)?;
            }
            dialog.Show(Some(owner.window()))?;
            path_of(&dialog.GetResult()?)
        };
        if let Ok(path) = ask() {
            post.send(Event::Open(path));
        }
    });
}

/// Asks where to put a copy, and writes it.
pub fn save_copy(window: HWND, pixels: Arc<Pixels>, near: Option<PathBuf>, post: Post) {
    let owner = Owner::new(window);
    aside(move || {
        let ask = || unsafe {
            let dialog: IFileSaveDialog =
                CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)?;
            let texts: Vec<(HSTRING, HSTRING)> = decode::SAVE_AS
                .iter()
                .map(|(name, ending)| (HSTRING::from(*name), HSTRING::from(format!("*.{ending}"))))
                .collect();
            let filters: Vec<COMDLG_FILTERSPEC> = texts
                .iter()
                .map(|(name, pattern)| COMDLG_FILTERSPEC {
                    pszName: PCWSTR(name.as_ptr()),
                    pszSpec: PCWSTR(pattern.as_ptr()),
                })
                .collect();
            dialog.SetFileTypes(&filters)?;
            // Follows the type that is chosen.
            dialog.SetDefaultExtension(&HSTRING::from(decode::SAVE_AS[0].1))?;
            if let Some(near) = &near {
                if let Some(folder) = near.parent().and_then(|folder| item(folder).ok()) {
                    dialog.SetFolder(&folder)?;
                }
                let stem = near.file_stem().unwrap_or_default();
                dialog.SetFileName(&HSTRING::from(stem))?;
            }
            dialog.Show(Some(owner.window()))?;
            path_of(&dialog.GetResult()?)
        };
        if let Ok(path) = ask() {
            let result = decode::save(&pixels, &path).map_err(|error| error.to_string());
            post.send(Event::Saved(result.map(|()| path)));
        }
    });
}

/// Puts a file into the recycle bin. Where there is none, Windows asks first.
pub fn recycle(window: HWND, path: PathBuf, post: Post) {
    /// `COPYENGINE_E_USER_CANCELLED`.
    const CANCELLED: HRESULT = HRESULT(0x8027_0000_u32 as i32);
    let owner = Owner::new(window);
    aside(move || {
        let recycle = || unsafe {
            let operation: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
            let flags = FOF_ALLOWUNDO | FOFX_ADDUNDORECORD;
            operation.SetOperationFlags(flags | FOFX_RECYCLEONDELETE | FOF_WANTNUKEWARNING)?;
            operation.SetOwnerWindow(owner.window())?;
            operation.DeleteItem(&item(&path)?, None)?;
            operation.PerformOperations()
        };
        let result = match recycle() {
            // The user changed their mind, and knows.
            Err(error) if error.code() == E_ABORT || error.code() == CANCELLED => return,
            Err(error) => Err(error.message()),
            Ok(()) if path.exists() => return,
            Ok(()) => Ok(()),
        };
        post.send(Event::Deleted(path, result));
    });
}

// ----------------------------------------------------------------------
//  Other programs
// ----------------------------------------------------------------------

/// Starts whatever Windows makes of a text: a program, a document, an address.
pub fn run(what: &HSTRING, verb: PCWSTR) -> Result<()> {
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC,
        lpVerb: verb,
        lpFile: PCWSTR(what.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut info) }
}

/// Opens the folder of a file, with the file selected.
pub fn reveal(path: PathBuf) {
    aside(move || unsafe {
        let mut id = std::ptr::null_mut();
        let name = HSTRING::from(path.as_path());
        if SHParseDisplayName(&name, None::<&IBindCtx>, &mut id, 0, None).is_ok() {
            let _ = SHOpenFolderAndSelectItems(id, None, 0);
            CoTaskMemFree(Some(id.cast_const().cast()));
        }
    });
}

/// Lets Windows ask for a program.
pub fn open_with(window: HWND, path: PathBuf) {
    let owner = Owner::new(window);
    aside(move || {
        let name = HSTRING::from(path.as_path());
        let info = OPENASINFO {
            pcszFile: PCWSTR(name.as_ptr()),
            pcszClass: PCWSTR::null(),
            oaifInFlags: OAIF_EXEC | OAIF_HIDE_REGISTRATION,
        };
        let _ = unsafe { SHOpenWithDialog(Some(owner.window()), &info) };
    });
}

/// Windows prints pictures itself, if it knows the format. It gets a copy of all others.
pub fn print(pixels: Arc<Pixels>, path: Option<PathBuf>, post: Post) {
    const KNOWN: [&str; 7] = ["bmp", "gif", "jpeg", "jpg", "png", "tif", "tiff"];
    aside(move || {
        let is_known = |path: &PathBuf| {
            let ending = path.extension().unwrap_or_default().to_ascii_lowercase();
            KNOWN.iter().any(|known| ending == *known)
        };
        let print = || {
            let path = match path.filter(is_known) {
                Some(path) => path,
                None => {
                    let copy = std::env::temp_dir().join("Lynceus.png");
                    decode::save(&pixels, &copy).map_err(|error| error.to_string())?;
                    copy
                }
            };
            run(&HSTRING::from(path.as_path()), w!("print")).map_err(|error| error.message())
        };
        if let Err(error) = print() {
            post.send(Event::Failed(error));
        }
    });
}
