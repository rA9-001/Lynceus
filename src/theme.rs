//! The colours, dark or light as set in Windows.

use crate::{gfx::Color, registry};
use windows::Win32::{Foundation::HWND, Graphics::Dwm::*, System::LibraryLoader::*};
use windows::core::{BOOL, PCSTR, w};

#[derive(Clone, Copy, PartialEq)]
pub struct Theme {
    pub dark: bool,
    /// Behind the title.
    pub frame: Color,
    /// Behind the picture.
    pub page: Color,
    /// Boxes that lie on the picture.
    pub field: Color,
    pub line: Color,
    pub hover: Color,
    pub text: Color,
    pub dim: Color,
    pub faint: Color,
    /// The eyes of a lynx.
    pub amber: Color,
    /// The two colours behind transparent pictures.
    pub squares: [Color; 2],
}

const DARK: Theme = Theme {
    dark: true,
    frame: 0xFF17_1814,
    page: 0xFF0D_0E0C,
    field: 0xFF20_211C,
    line: 0xFF34_352E,
    hover: 0xFF2C_2D26,
    text: 0xFFEF_EEE8,
    dim: 0xFFA9_A89C,
    faint: 0xFF74_7368,
    amber: 0xFFE9_B03A,
    squares: [0xFF1E_1F1B, 0xFF2A_2B26],
};

const LIGHT: Theme = Theme {
    dark: false,
    frame: 0xFFF6_F5F1,
    page: 0xFFE9_E8E2,
    field: 0xFFFD_FCFA,
    line: 0xFFD8_D6CC,
    hover: 0xFFE9_E7DE,
    text: 0xFF20_1F19,
    dim: 0xFF66_6458,
    faint: 0xFF96_9486,
    amber: 0xFFB0_7A08,
    squares: [0xFFFF_FFFF, 0xFFE4_E3DE],
};

impl Theme {
    pub fn of_windows() -> Self {
        const PLACE: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
        let light = registry::number(registry::USER, PLACE, "AppsUseLightTheme");
        if light == Some(0) { DARK } else { LIGHT }
    }

    /// For what is written on the black of full screen.
    pub fn on_black() -> Self {
        DARK
    }

    /// Title bar shadow, menus and dialogs come from Windows and have to be told.
    pub fn apply(&self, window: HWND) {
        let dark = BOOL::from(self.dark);
        let _ = unsafe {
            let value = (&raw const dark).cast();
            DwmSetWindowAttribute(window, DWMWA_USE_IMMERSIVE_DARK_MODE, value, 4)
        };
        dark_menus(self.dark);
    }
}

/// Dark menus have existed since Windows 10 1903, without a name but with a number that has stayed
/// the same ever since. If it is missing, menus are light.
fn dark_menus(dark: bool) {
    unsafe {
        let Ok(uxtheme) = LoadLibraryExW(w!("uxtheme.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
        else {
            return;
        };
        const SET_PREFERRED_APP_MODE: usize = 135;
        const FLUSH_MENU_THEMES: usize = 136;
        let ordinal = |number: usize| GetProcAddress(uxtheme, PCSTR(number as *const u8));
        if let (Some(set), Some(flush)) =
            (ordinal(SET_PREFERRED_APP_MODE), ordinal(FLUSH_MENU_THEMES))
        {
            const FORCE_DARK: i32 = 2;
            const FORCE_LIGHT: i32 = 3;
            let set: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(set);
            set(if dark { FORCE_DARK } else { FORCE_LIGHT });
            flush();
        }
    }
}
