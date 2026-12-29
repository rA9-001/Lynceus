//! The pictures next to the open one, in the order of the Explorer.

use crate::decode;
use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
};
use windows::{Win32::UI::Shell::StrCmpLogicalW, core::HSTRING};

#[derive(Default)]
pub struct Folder {
    pub files: Vec<PathBuf>,
}

/// Lists a folder. One that cannot be read is empty. `open` is part of it even if nothing in its
/// name says that it is a picture.
pub fn scan(path: &Path, open: Option<&Path>) -> Vec<PathBuf> {
    let is_open = |name: &OsStr| open.and_then(Path::file_name) == Some(name);
    let entries = std::fs::read_dir(path).into_iter().flatten().flatten();
    let mut files: Vec<(HSTRING, PathBuf)> = entries
        .filter(|entry| {
            let name = entry.file_name();
            decode::is_picture(Path::new(&name)) || is_open(&name)
        })
        .filter(|entry| !entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| (HSTRING::from(entry.file_name().as_os_str()), entry.path()))
        .collect();
    // "photo2" comes before "photo10".
    files.sort_by(|a, b| unsafe { StrCmpLogicalW(&a.0, &b.0) }.cmp(&0));
    files.into_iter().map(|(_, path)| path).collect()
}

/// Windows does not care how a name is written.
pub fn same(a: &Path, b: &Path) -> bool {
    let (a, b) = (a.as_os_str(), b.as_os_str());
    a.eq_ignore_ascii_case(b)
        || !a.is_ascii() && a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

impl Folder {
    pub fn position(&self, file: &Path) -> Option<usize> {
        self.files.iter().position(|other| same(other, file))
    }

    /// The file that many places away from another one. Goes on at the other end.
    pub fn neighbour(&self, file: &Path, distance: isize) -> Option<&PathBuf> {
        let count = self.files.len() as isize;
        let at = (self.position(file)? as isize + distance).rem_euclid(count);
        self.files.get(at as usize)
    }

    /// Takes out a file and returns the one to show in its place.
    pub fn remove(&mut self, file: &Path) -> Option<PathBuf> {
        let at = self.position(file)?;
        self.files.remove(at);
        let next = self.files.get(at).or(self.files.last());
        next.cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(folder: &Folder) -> Vec<&str> {
        folder
            .files
            .iter()
            .map(|path| path.file_name().unwrap().to_str().unwrap())
            .collect()
    }

    #[test]
    fn pictures_are_listed_the_way_the_explorer_does_it() {
        let place = std::env::temp_dir().join(format!("lynceus-folder-{}", std::process::id()));
        std::fs::create_dir_all(place.join("folder.png")).unwrap();
        for name in [
            "photo10.jpg",
            "photo2.JPG",
            "photo1.heic",
            "notes.txt",
            "Übung.gif",
        ] {
            std::fs::write(place.join(name), "").unwrap();
        }
        let mut folder = Folder {
            files: scan(&place, None),
        };
        assert_eq!(
            names(&folder),
            ["photo1.heic", "photo2.JPG", "photo10.jpg", "Übung.gif"]
        );
        assert_eq!(scan(&place, Some(&place.join("notes.txt"))).len(), 5);

        let next = |folder: &Folder, name: &str, distance: isize| {
            let found = folder.neighbour(&place.join(name), distance)?;
            Some(found.file_name()?.to_str()?.to_owned())
        };
        assert_eq!(next(&folder, "PHOTO2.jpg", 1).unwrap(), "photo10.jpg");
        assert_eq!(next(&folder, "übung.GIF", 1).unwrap(), "photo1.heic");
        assert_eq!(next(&folder, "photo1.heic", -1).unwrap(), "Übung.gif");
        assert_eq!(next(&folder, "gone.png", 1), None);

        let after = folder.remove(&place.join("photo2.jpg")).unwrap();
        assert_eq!(after, place.join("photo10.jpg"));
        assert_eq!(folder.remove(&place.join("Übung.gif")).unwrap(), after);
        assert_eq!(names(&folder), ["photo1.heic", "photo10.jpg"]);
        std::fs::remove_dir_all(place).unwrap();
    }

    #[test]
    fn a_missing_folder_is_empty() {
        assert!(scan(Path::new(r"C:\no such folder"), None).is_empty());
        assert_eq!(Folder::default().neighbour(Path::new("x"), 1), None);
    }
}
