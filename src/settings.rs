//! What survives a restart, in `%AppData%\Lynceus\settings.txt`: one `name = value` per line.

use crate::loc::{self, Language};
use std::{fmt::Write, fs, path::PathBuf};

#[derive(Clone, PartialEq, Debug)]
pub struct Settings {
    pub language: Language,
    /// The normal, not maximised, window in pixels: left, top, width, height.
    pub window: Option<[i32; 4]>,
    /// Every window starts maximised. Without that, it is as large as the last one was when it
    /// was not maximised.
    pub start_maximized: bool,
    /// The panel with everything there is to know about a picture.
    pub info: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            language: loc::of_windows(),
            window: None,
            start_maximized: true,
            info: false,
        }
    }
}

/// `LYNCEUS_PROFILE` names a folder to use instead of the real one, to try a build without
/// disturbing the installed one.
fn file() -> Option<PathBuf> {
    let profile = std::env::var_os("LYNCEUS_PROFILE").map(PathBuf::from);
    let real = || Some(PathBuf::from(std::env::var_os("APPDATA")?).join("Lynceus"));
    Some(profile.or_else(real)?.join("settings.txt"))
}

impl Settings {
    /// A missing or damaged file means defaults. It must never keep the window from opening.
    pub fn load() -> Self {
        let text = file().and_then(|file| fs::read_to_string(file).ok());
        text.map(|text| Self::parse(&text)).unwrap_or_default()
    }

    /// Changes something, here and in the file. Another window may have changed something else
    /// there in the meantime, and that stays.
    pub fn change(&mut self, change: impl Fn(&mut Self)) {
        change(self);
        let mut saved = Self::load();
        change(&mut saved);
        saved.save();
    }

    /// Losing preferences is not worth an error message.
    fn save(&self) {
        if let Some(file) = file() {
            let _ = file.parent().map(fs::create_dir_all);
            let _ = fs::write(file, self.to_text());
        }
    }

    fn parse(text: &str) -> Self {
        let mut s = Self::default();
        for (name, value) in text.lines().filter_map(|line| line.split_once(" = ")) {
            match name {
                "language" if value == "German" => s.language = Language::German,
                "language" => s.language = Language::English,
                "window" => {
                    let numbers = value.split(' ').map_while(|number| number.parse().ok());
                    s.window = numbers.collect::<Vec<i32>>().try_into().ok();
                }
                "start_maximized" => s.start_maximized = value == "true",
                "info" => s.info = value == "true",
                _ => {}
            }
        }
        s
    }

    fn to_text(&self) -> String {
        let mut out = String::new();
        let mut line = |name: &str, value: String| {
            let _ = writeln!(out, "{name} = {value}");
        };
        line("language", format!("{:?}", self.language));
        if let Some(window) = self.window {
            line("window", window.map(|number| number.to_string()).join(" "));
        }
        line("start_maximized", self.start_maximized.to_string());
        line("info", self.info.to_string());
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_written_is_read_again() {
        let settings = Settings {
            language: Language::German,
            window: Some([-1200, 10, 900, 600]),
            start_maximized: false,
            info: true,
        };
        assert_eq!(Settings::parse(&settings.to_text()), settings);
    }

    #[test]
    fn settings_of_version_0_1_start_maximised() {
        let text = "language = German\nwindow = 1 2 900 600\nmaximized = false\ninfo = false\n";
        assert!(Settings::parse(text).start_maximized);
    }

    #[test]
    fn nonsense_falls_back_to_the_defaults() {
        let text = "window = 1 2 x\ninfo = maybe\nnothing\n = \n";
        assert_eq!(Settings::parse(text), Settings::default());
    }
}
