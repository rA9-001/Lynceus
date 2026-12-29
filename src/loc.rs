//! Every piece of text Lynceus shows, in both languages side by side. A missing translation or a
//! mistyped key does not compile.

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use windows::Win32::Globalization::GetUserDefaultUILanguage;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Language {
    English,
    German,
}

static GERMAN: AtomicBool = AtomicBool::new(false);

pub fn language() -> Language {
    if GERMAN.load(Relaxed) {
        Language::German
    } else {
        Language::English
    }
}

pub fn set_language(language: Language) {
    GERMAN.store(language == Language::German, Relaxed);
}

/// The language Windows itself is in.
pub fn of_windows() -> Language {
    const GERMAN: u16 = 0x07;
    let language = unsafe { GetUserDefaultUILanguage() };
    if language & 0x3FF == GERMAN {
        Language::German
    } else {
        Language::English
    }
}

macro_rules! texts {
    ($($key:ident: $english:expr, $german:expr;)*) => {
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        pub enum Key { $($key),* }

        impl Key {
            #[cfg(test)]
            const ALL: &'static [Key] = &[$(Key::$key),*];

            const fn both(self) -> (&'static str, &'static str) {
                match self { $(Key::$key => ($english, $german)),* }
            }
        }
    };
}

/// The text for a key in the current language.
pub fn t(key: Key) -> &'static str {
    let (english, german) = key.both();
    if language() == Language::German {
        german
    } else {
        english
    }
}

/// The text with `{0}`, `{1}` … replaced.
pub fn tf(key: Key, args: &[&str]) -> String {
    let mut text = t(key).to_owned();
    for (i, arg) in args.iter().enumerate() {
        text = text.replace(&format!("{{{i}}}"), arg);
    }
    text
}

texts! {
    // ---------- Buttons and menu ----------
    Open: "Open…", "Öffnen…";
    Copy: "Copy", "Kopieren";
    CopyPath: "Copy path", "Pfad kopieren";
    Paste: "Paste", "Einfügen";
    Save: "Save a copy…", "Kopie speichern…";
    Turn: "Rotate and flip", "Drehen und spiegeln";
    RotateRight: "Rotate right", "Nach rechts drehen";
    RotateLeft: "Rotate left", "Nach links drehen";
    FlipAcross: "Flip horizontally", "Horizontal spiegeln";
    FlipDown: "Flip vertically", "Vertikal spiegeln";
    Reveal: "Show in folder", "Im Ordner anzeigen";
    OpenWith: "Open with…", "Öffnen mit…";
    Print: "Print…", "Drucken…";
    Delete: "Delete", "Löschen";
    FullScreen: "Full screen", "Vollbild";
    Slideshow: "Slideshow", "Diashow";
    Info: "Information", "Informationen";
    Pause: "Pause", "Anhalten";
    Play: "Play", "Abspielen";
    Default: "Open pictures with Lynceus", "Bilder mit Lynceus öffnen";
    Settings: "Settings", "Einstellungen";
    StartMaximised: "Always start maximised", "Immer maximiert starten";
    Language: "Language", "Sprache";
    About: "Lynceus {0}", "Lynceus {0}";
    Del: "Del", "Entf";
    Ctrl: "Ctrl", "Strg";
    Shift: "Shift", "Umschalt";
    Space: "Space", "Leertaste";

    // ---------- Messages ----------
    Empty: "Drop a picture here", "Bild hierher ziehen";
    EmptyHint: "or open one with a click or {0}", "oder mit einem Klick oder {0} öffnen";
    Opening: "Opening…", "Wird geöffnet…";
    CannotShow: "This file cannot be shown", "Diese Datei lässt sich nicht anzeigen";
    Unknown: "Lynceus does not know this format.", "Lynceus kennt dieses Format nicht.";
    TooLarge: "The picture is too large for the free memory.",
        "Das Bild ist zu groß für den freien Arbeitsspeicher.";
    Paused: "Paused", "Angehalten";
    Copied: "Picture copied", "Bild kopiert";
    PathCopied: "Path copied", "Pfad kopiert";
    Saved: "Saved as {0}", "Gespeichert als {0}";
    Deleted: "Moved to the Recycle Bin", "In den Papierkorb verschoben";
    NothingToPaste: "There is no picture on the clipboard", "Kein Bild in der Zwischenablage";
    NoPictures: "There are no pictures in this folder", "In diesem Ordner sind keine Bilder";
    LastDeleted: "That was the last picture in this folder",
        "Das war das letzte Bild in diesem Ordner";
    Failed: "That did not work. {0}", "Das hat nicht geklappt. {0}";
    ChooseDefault: "Choose Lynceus there for the types you want",
        "Dort Lynceus für die gewünschten Dateitypen auswählen";
    Clipboard: "Clipboard", "Zwischenablage";
    AllPictures: "All pictures", "Alle Bilder";
    AllFiles: "All files", "Alle Dateien";

    // ---------- Information ----------
    Page: "Page {0} of {1}", "Seite {0} von {1}";
    Folder: "Folder", "Ordner";
    Format: "Format", "Format";
    Dimensions: "Dimensions", "Abmessungen";
    Megapixels: "{0} megapixels", "{0} Megapixel";
    FileSize: "File size", "Dateigröße";
    Changed: "Changed", "Geändert";
    Taken: "Taken", "Aufgenommen";
    Camera: "Camera", "Kamera";
    Lens: "Lens", "Objektiv";
    Exposure: "Exposure", "Belichtung";
    FocalLength: "Focal length", "Brennweite";
    Place: "Place", "Ort";
    Software: "Software", "Software";
    Kind: "{0} picture", "{0}-Bild";
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_languages_have_the_same_gaps_to_fill() {
        for key in Key::ALL {
            let (english, german) = key.both();
            assert!(!english.is_empty() && !german.is_empty());
            for gap in ["{0}", "{1}", "{2}"] {
                assert_eq!(english.contains(gap), german.contains(gap), "{key:?}");
            }
        }
        assert_eq!(tf(Key::Page, &["1", "2"]), "Page 1 of 2");
    }
}
