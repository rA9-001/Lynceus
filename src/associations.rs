//! Tells Windows which files Lynceus opens.
//!
//! Everything here is written under `HKEY_CURRENT_USER`, so it needs neither an installer nor an
//! administrator, and [`remove`] takes all of it away again. Which program a double-click starts
//! is protected by Windows: only the user may change that, in the settings. Types that no program
//! opens yet are the exception, and Lynceus takes those.

use crate::{
    decode,
    loc::{Key as Text, t, tf},
    registry::{CLASSES, Key, USER, read},
    shell,
};
use std::path::{Path, PathBuf};
use windows::{
    Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify},
    core::{HSTRING, PCWSTR, Result},
};

const APP: &str = "Lynceus";
const SELF: &str = r"Software\Lynceus";
const CAPABILITIES: &str = r"Software\Lynceus\Capabilities";
const REGISTERED: &str = r"Software\RegisteredApplications";
const OWN_CLASSES: &str = r"Software\Classes";
const CHOICES: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts";

fn endings() -> impl Iterator<Item = &'static str> {
    decode::OTHERS.iter().chain(decode::RAW).copied()
}

/// The name Windows knows a type of ours by.
fn class(ending: &str) -> String {
    format!("{APP}.{ending}")
}

fn exe() -> PathBuf {
    std::env::current_exe().unwrap_or_default()
}

fn registered() -> Option<String> {
    read(USER, SELF, "Path").filter(|path| !path.is_empty())
}

pub fn is_on() -> bool {
    registered().is_some()
}

/// The program was moved since then, so Windows would look for it in the wrong place.
pub fn repair() {
    if registered().is_some_and(|path| !path.eq_ignore_ascii_case(&exe().to_string_lossy())) {
        let _ = register(&exe());
    }
}

pub fn turn_on() -> Result<()> {
    register(&exe())?;
    endings().filter(|ending| is_free(ending)).for_each(claim);
    changed();
    Ok(())
}

fn register(exe: &Path) -> Result<()> {
    if let Some(old) = registered() {
        remove_program(Path::new(&old));
    }
    let command = format!("\"{}\" \"%1\"", exe.display());
    let icon = format!("\"{}\",0", exe.display());
    let own = |path: &str| Key::create(USER, &format!(r"{OWN_CLASSES}\{path}"));

    let name = exe.file_name().unwrap_or_default().to_string_lossy();
    let program = format!(r"Applications\{name}");
    own(&program)?.set("FriendlyAppName", APP)?;
    own(&format!(r"{program}\DefaultIcon"))?.set("", &icon)?;
    own(&format!(r"{program}\shell\open\command"))?.set("", &command)?;
    let supported = own(&format!(r"{program}\SupportedTypes"))?;

    let capabilities = Key::create(USER, CAPABILITIES)?;
    capabilities.set("ApplicationName", APP)?;
    capabilities.set("ApplicationDescription", env!("CARGO_PKG_DESCRIPTION"))?;
    capabilities.set("ApplicationIcon", &icon)?;
    let types = Key::create(USER, &format!(r"{CAPABILITIES}\FileAssociations"))?;

    for ending in endings() {
        let class = class(ending);
        own(&class)?.set("", &tf(Text::Kind, &[&ending.to_uppercase()]))?;
        own(&format!(r"{class}\DefaultIcon"))?.set("", &icon)?;
        own(&format!(r"{class}\shell\open"))?.set("", t(Text::Open).trim_end_matches('…'))?;
        own(&format!(r"{class}\shell\open\command"))?.set("", &command)?;
        // Puts Lynceus into the list of "Open with".
        own(&format!(r".{ending}\OpenWithProgIds"))?.set(&class, "")?;
        supported.set(&format!(".{ending}"), "")?;
        types.set(&format!(".{ending}"), &class)?;
    }
    Key::create(USER, REGISTERED)?.set(APP, CAPABILITIES)?;
    Key::create(USER, SELF)?.set("Path", &exe.to_string_lossy())?;
    changed();
    Ok(())
}

/// No program opens files of this type, neither for this user nor for everybody.
fn is_free(ending: &str) -> bool {
    if read(USER, &format!(r"{CHOICES}\.{ending}\UserChoice"), "ProgId").is_some() {
        return false;
    }
    let class = read(CLASSES, &format!(".{ending}"), "").filter(|class| !class.is_empty());
    class.is_none_or(|class| {
        let path = |verb: &str| format!(r"{class}\shell\{verb}\command");
        ["open", "edit"]
            .iter()
            .all(|verb| Key::open(CLASSES, &path(verb)).is_none())
    })
}

fn claim(ending: &str) {
    if let Ok(key) = Key::create(USER, &format!(r"{OWN_CLASSES}\.{ending}")) {
        let _ = key.set("", &class(ending));
    }
}

pub fn remove() {
    remove_program(&registered().map_or_else(exe, PathBuf::from));
    let Some(classes) = Key::open_writable(USER, OWN_CLASSES) else {
        return;
    };
    for ending in endings() {
        let class = class(ending);
        classes.delete_tree(&class);
        // Other programs share these two, and only what is ours goes.
        if let Some(key) = Key::open_writable(USER, &format!(r"{OWN_CLASSES}\.{ending}"))
            && key.get("").is_some_and(|value| value == class)
        {
            key.delete_value("");
        }
        let list = format!(r"{OWN_CLASSES}\.{ending}\OpenWithProgIds");
        if let Some(key) = Key::open_writable(USER, &list) {
            key.delete_value(&class);
        }
    }
    if let Some(key) = Key::open_writable(USER, REGISTERED) {
        key.delete_value(APP);
    }
    if let Some(key) = Key::open_writable(USER, "Software") {
        key.delete_tree(APP);
    }
    changed();
}

fn remove_program(exe: &Path) {
    let name = exe.file_name().unwrap_or_default().to_string_lossy();
    if let Some(classes) = Key::open_writable(USER, OWN_CLASSES)
        && !name.is_empty()
    {
        classes.delete_tree(&format!(r"Applications\{name}"));
    }
}

/// Otherwise, the Explorer would notice it after the next start.
fn changed() {
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}

/// Opens the page of Windows where the user chooses what Lynceus opens.
pub fn open_settings() -> Result<()> {
    let page = format!("ms-settings:defaultapps?registeredAppUser={APP}");
    shell::run(&HSTRING::from(page), PCWSTR::null())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, RegCreateKeyW, RegDeleteTreeW, RegOverridePredefKey,
    };

    /// Works on a copy of `HKEY_CURRENT_USER`, so that nothing real is touched.
    #[test]
    fn everything_that_is_written_can_be_removed() {
        const ROOT: &str = r"Software\LynceusTest";
        let mut root = HKEY::default();
        unsafe {
            RegCreateKeyW(HKEY_CURRENT_USER, &HSTRING::from(ROOT), &mut root)
                .ok()
                .unwrap();
            RegOverridePredefKey(HKEY_CURRENT_USER, Some(root))
                .ok()
                .unwrap();
        }
        // Belongs to somebody else and has to stay.
        let others = r"Software\Classes\.png\OpenWithProgIds";
        Key::create(USER, others)
            .unwrap()
            .set("Other.png", "")
            .unwrap();

        register(Path::new(r"C:\old\Eye.exe")).unwrap();
        let command = read(USER, r"Software\Classes\Lynceus.png\shell\open\command", "");
        assert_eq!(command.unwrap(), r#""C:\old\Eye.exe" "%1""#);
        let types = r"Software\Lynceus\Capabilities\FileAssociations";
        assert_eq!(read(USER, types, ".cr2").unwrap(), "Lynceus.cr2");
        repair();
        assert_eq!(registered().unwrap(), exe().to_string_lossy());
        assert!(Key::open(USER, r"Software\Classes\Applications\Eye.exe").is_none());
        claim("qoi");
        assert_eq!(
            read(USER, r"Software\Classes\.qoi", "").unwrap(),
            "Lynceus.qoi"
        );

        remove();
        assert!(!is_on());
        for path in [SELF, r"Software\Classes\Lynceus.png"] {
            assert!(Key::open(USER, path).is_none(), "{path}");
        }
        assert_eq!(read(USER, REGISTERED, APP), None);
        assert_eq!(read(USER, r"Software\Classes\.qoi", ""), None);
        assert_eq!(read(USER, others, "Lynceus.png"), None);
        assert!(read(USER, others, "Other.png").is_some());

        unsafe {
            RegOverridePredefKey(HKEY_CURRENT_USER, None).ok().unwrap();
            let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(ROOT));
        }
    }
}
