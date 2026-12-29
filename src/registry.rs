//! The little of the registry Lynceus needs, for string values only.

use windows::{
    Win32::System::Registry::*,
    core::{HSTRING, PCWSTR, Result},
};

pub const USER: HKEY = HKEY_CURRENT_USER;
pub const CLASSES: HKEY = HKEY_CLASSES_ROOT;

pub struct Key(HKEY);

impl Key {
    /// Opens a key for writing, creating it and its parents if needed.
    pub fn create(root: HKEY, path: &str) -> Result<Self> {
        let mut key = HKEY::default();
        unsafe {
            RegCreateKeyExW(
                root,
                &HSTRING::from(path),
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_READ | KEY_WRITE,
                None,
                &mut key,
                None,
            )
            .ok()?;
        }
        Ok(Self(key))
    }

    fn open_with(root: HKEY, path: &str, access: REG_SAM_FLAGS) -> Option<Self> {
        let mut key = HKEY::default();
        unsafe { RegOpenKeyExW(root, &HSTRING::from(path), None, access, &mut key) }
            .ok()
            .ok()?;
        Some(Self(key))
    }

    pub fn open(root: HKEY, path: &str) -> Option<Self> {
        Self::open_with(root, path, KEY_READ)
    }

    pub fn open_writable(root: HKEY, path: &str) -> Option<Self> {
        Self::open_with(root, path, KEY_READ | KEY_WRITE)
    }

    /// Writes a string. The empty name is the key's default value.
    pub fn set(&self, name: &str, value: &str) -> Result<()> {
        let bytes: Vec<u8> = value
            .encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect();
        unsafe { RegSetValueExW(self.0, &HSTRING::from(name), None, REG_SZ, Some(&bytes)) }.ok()
    }

    pub fn get(&self, name: &str) -> Option<String> {
        let name = HSTRING::from(name);
        let mut bytes = 0u32;
        unsafe {
            let flags = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ;
            RegGetValueW(self.0, None, &name, flags, None, None, Some(&mut bytes))
                .ok()
                .ok()?;
            let mut buffer = vec![0u16; bytes as usize / 2 + 1];
            bytes = buffer.len() as u32 * 2;
            RegGetValueW(
                self.0,
                None,
                &name,
                flags,
                None,
                Some(buffer.as_mut_ptr().cast()),
                Some(&mut bytes),
            )
            .ok()
            .ok()?;
            let end = buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len());
            Some(String::from_utf16_lossy(&buffer[..end]))
        }
    }

    pub fn delete_value(&self, name: &str) {
        let _ = unsafe { RegDeleteValueW(self.0, &HSTRING::from(name)) };
    }

    pub fn delete_tree(&self, path: &str) {
        let _ = unsafe { RegDeleteTreeW(self.0, &HSTRING::from(path)) };
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

/// One value, if the key and the value both exist.
pub fn read(root: HKEY, path: &str, name: &str) -> Option<String> {
    Key::open(root, path)?.get(name)
}

pub fn number(root: HKEY, path: &str, name: &str) -> Option<u32> {
    let (mut value, mut bytes) = (0u32, 4);
    let (path, name) = (HSTRING::from(path), HSTRING::from(name));
    let start = Some((&raw mut value).cast());
    unsafe {
        RegGetValueW(
            root,
            &path,
            &name,
            RRF_RT_REG_DWORD,
            None,
            start,
            Some(&mut bytes),
        )
    }
    .ok()
    .ok()?;
    Some(value)
}
