//! Everything one can tell the viewer to do, whether with a key, a button or the menu.

use crate::{
    associations,
    loc::{Key as Text, Language, language, t, tf},
    shell::Entry,
};
use windows::Win32::UI::Input::KeyboardAndMouse::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command {
    Next,
    Previous,
    First,
    Last,
    NextPage,
    PreviousPage,
    ZoomIn,
    ZoomOut,
    Fit,
    Actual,
    /// Between the two before.
    ToggleZoom,
    /// By that many steps to the right and down.
    Pan(i32, i32),
    RotateRight,
    RotateLeft,
    FlipAcross,
    FlipDown,
    /// An animation stops or goes on, and with a picture, the next one follows.
    Space,
    StepFrame,
    FullScreen,
    Slideshow,
    Info,
    Open,
    Save,
    Copy,
    CopyPath,
    Paste,
    Delete,
    Reveal,
    OpenWith,
    Print,
    Reload,
    StartMaximised,
    Speak(Language),
    Default,
    About,
    /// Out of full screen, or out of the program.
    Leave,
    Close,
}

#[derive(Clone, Copy, Default)]
pub struct Held {
    pub ctrl: bool,
    pub shift: bool,
}

impl Command {
    pub fn of_key(key: u16, held: Held) -> Option<Self> {
        let Held { ctrl, shift } = held;
        Some(match VIRTUAL_KEY(key) {
            VK_LEFT if ctrl => Self::Pan(-1, 0),
            VK_RIGHT if ctrl => Self::Pan(1, 0),
            VK_UP => Self::Pan(0, -1),
            VK_DOWN => Self::Pan(0, 1),
            VK_RIGHT => Self::Next,
            VK_LEFT | VK_BACK => Self::Previous,
            VK_HOME => Self::First,
            VK_END => Self::Last,
            VK_NEXT => Self::NextPage,
            VK_PRIOR => Self::PreviousPage,
            VK_OEM_PLUS | VK_ADD => Self::ZoomIn,
            VK_OEM_MINUS | VK_SUBTRACT => Self::ZoomOut,
            VK_0 | VK_NUMPAD0 => Self::Fit,
            VK_1 | VK_NUMPAD1 => Self::Actual,
            VK_SPACE => Self::Space,
            VK_OEM_PERIOD => Self::StepFrame,
            VK_DELETE => Self::Delete,
            VK_ESCAPE => Self::Leave,
            VK_F11 | VK_RETURN => Self::FullScreen,
            VK_F5 if ctrl => Self::Reload,
            VK_F5 => Self::Slideshow,
            VK_C if ctrl && shift => Self::CopyPath,
            VK_C if ctrl => Self::Copy,
            VK_V if ctrl => Self::Paste,
            VK_S if ctrl => Self::Save,
            VK_P if ctrl => Self::Print,
            VK_W if ctrl => Self::Close,
            VK_R if ctrl => Self::Reload,
            VK_O => Self::Open,
            _ if ctrl => return None,
            VK_F => Self::FullScreen,
            VK_I => Self::Info,
            VK_R => Self::RotateRight,
            VK_L => Self::RotateLeft,
            VK_H => Self::FlipAcross,
            VK_V => Self::FlipDown,
            _ => return None,
        })
    }

    /// Holding the key does it again and again.
    pub fn repeats(self) -> bool {
        use Command::*;
        matches!(
            self,
            Next | Previous | NextPage | PreviousPage | ZoomIn | ZoomOut | Pan(..) | StepFrame
        )
    }
}

/// What the menu has to know about the picture.
#[derive(Clone, Copy, Default)]
pub struct State {
    /// There is one.
    pub picture: bool,
    /// It is in a file.
    pub file: bool,
    pub info: bool,
    pub full: bool,
    /// Every window starts that way.
    pub start_maximised: bool,
    pub slideshow: bool,
    /// Whether it moves right now, if it can.
    pub plays: Option<bool>,
}

pub fn menu(state: State) -> Vec<Entry<Command>> {
    let State { picture, file, .. } = state;
    let entry = |text: Text, keys: String, enabled: bool, what: Command| Entry::Command {
        text: t(text).into(),
        keys,
        enabled,
        checked: false,
        what,
    };
    let checked = |text: &str, keys: &str, checked: bool, what: Command| Entry::Command {
        text: text.into(),
        keys: keys.into(),
        enabled: true,
        checked,
        what,
    };
    let key = |letter: &str| letter.to_owned();
    let ctrl = |letter: &str| format!("{}+{letter}", t(Text::Ctrl));
    let ctrl_shift = |letter: &str| format!("{}+{}+{letter}", t(Text::Ctrl), t(Text::Shift));
    let is = |other: Language| language() == other;

    let mut entries = vec![
        entry(Text::Open, ctrl("O"), true, Command::Open),
        entry(Text::Save, ctrl("S"), picture, Command::Save),
        Entry::Line,
        entry(Text::Copy, ctrl("C"), picture, Command::Copy),
        entry(Text::CopyPath, ctrl_shift("C"), file, Command::CopyPath),
        entry(Text::Paste, ctrl("V"), true, Command::Paste),
        Entry::Line,
        Entry::Menu(
            t(Text::Turn),
            vec![
                entry(Text::RotateRight, key("R"), picture, Command::RotateRight),
                entry(Text::RotateLeft, key("L"), picture, Command::RotateLeft),
                entry(Text::FlipAcross, key("H"), picture, Command::FlipAcross),
                entry(Text::FlipDown, key("V"), picture, Command::FlipDown),
            ],
        ),
    ];
    if let Some(plays) = state.plays {
        let text = if plays { Text::Pause } else { Text::Play };
        entries.push(entry(text, t(Text::Space).into(), true, Command::Space));
    }
    entries.extend([
        checked(t(Text::FullScreen), "F", state.full, Command::FullScreen),
        checked(
            t(Text::Slideshow),
            "F5",
            state.slideshow,
            Command::Slideshow,
        ),
        checked(t(Text::Info), "I", state.info, Command::Info),
        Entry::Line,
        entry(Text::Reveal, String::new(), file, Command::Reveal),
        entry(Text::OpenWith, String::new(), file, Command::OpenWith),
        entry(Text::Print, ctrl("P"), picture, Command::Print),
        entry(Text::Delete, t(Text::Del).into(), file, Command::Delete),
        Entry::Line,
        checked(
            t(Text::Default),
            "",
            associations::is_on(),
            Command::Default,
        ),
        Entry::Menu(
            t(Text::Settings),
            vec![
                checked(
                    t(Text::StartMaximised),
                    "",
                    state.start_maximised,
                    Command::StartMaximised,
                ),
                Entry::Menu(
                    t(Text::Language),
                    vec![
                        checked(
                            "English",
                            "",
                            is(Language::English),
                            Command::Speak(Language::English),
                        ),
                        checked(
                            "Deutsch",
                            "",
                            is(Language::German),
                            Command::Speak(Language::German),
                        ),
                    ],
                ),
            ],
        ),
        checked(
            &tf(Text::About, &[env!("CARGO_PKG_VERSION")]),
            "",
            false,
            Command::About,
        ),
    ]);
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_mean_something_else_with_ctrl() {
        let press = |key: VIRTUAL_KEY, ctrl, shift| Command::of_key(key.0, Held { ctrl, shift });
        assert_eq!(press(VK_V, false, false), Some(Command::FlipDown));
        assert_eq!(press(VK_V, true, false), Some(Command::Paste));
        assert_eq!(press(VK_C, true, true), Some(Command::CopyPath));
        assert_eq!(press(VK_C, false, false), None);
        assert_eq!(press(VK_L, true, false), None);
        assert_eq!(press(VK_LEFT, false, false), Some(Command::Previous));
    }
}
