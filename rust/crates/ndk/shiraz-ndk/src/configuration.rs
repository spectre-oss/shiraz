// SPDX-License-Identifier: GPL-3.0-only
//! Android resource configuration. The public fields are the getter/setter pairs.
//! Change masks follow include/shiraz/ndk/configuration.h.

pub const MCC: u32 = 1;
pub const MNC: u32 = 2;
pub const LOCALE: u32 = 4;
pub const TOUCHSCREEN: u32 = 8;
pub const KEYBOARD: u32 = 16;
pub const KEYBOARD_HIDDEN: u32 = 32;
pub const NAVIGATION: u32 = 64;
pub const ORIENTATION: u32 = 128;
pub const DENSITY: u32 = 256;
pub const SCREEN_SIZE: u32 = 512;
pub const VERSION: u32 = 1024;
pub const SCREEN_LAYOUT: u32 = 2048;
pub const UI_MODE: u32 = 4096;
pub const SMALLEST_SCREEN_SIZE: u32 = 8192;
pub const LAYOUTDIR: u32 = 16384;
pub const SCREEN_ROUND: u32 = 32768;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Configuration {
    pub mcc: i32,
    pub mnc: i32,
    pub language: [u8; 2],
    pub country: [u8; 2],
    pub orientation: i32,
    pub touchscreen: i32,
    pub density: i32,
    pub keyboard: i32,
    pub navigation: i32,
    pub keys_hidden: i32,
    pub nav_hidden: i32,
    pub sdk_version: i32,
    pub screen_size: i32,
    pub screen_long: i32,
    pub screen_round: i32,
    pub ui_mode_type: i32,
    pub ui_mode_night: i32,
    pub screen_width_dp: i32,
    pub screen_height_dp: i32,
    pub smallest_screen_width_dp: i32,
    pub layout_direction: i32,
}
impl Default for Configuration {
    fn default() -> Self {
        Self {
            mcc: 0,
            mnc: 0,
            language: [0; 2],
            country: [0; 2],
            orientation: 0,
            touchscreen: 0,
            density: 0,
            keyboard: 0,
            navigation: 0,
            keys_hidden: 0,
            nav_hidden: 0,
            sdk_version: i32::from(shiraz_types::android::SdkLevel::from_environment().level()),
            screen_size: 0,
            screen_long: 0,
            screen_round: 0,
            ui_mode_type: 0,
            ui_mode_night: 0,
            screen_width_dp: 0,
            screen_height_dp: 0,
            smallest_screen_width_dp: 0,
            layout_direction: 0,
        }
    }
}

impl Configuration {
    pub fn from_locale(locale: &str) -> Self {
        let (language, country) = match locale.as_bytes() {
            [a @ b'a'..=b'z', b @ b'a'..=b'z', rest @ ..] => {
                let country = match rest {
                    [b'_' | b'-', c @ b'A'..=b'Z', d @ b'A'..=b'Z', ..] => [*c, *d],
                    _ => [0; 2],
                };
                ([*a, *b], country)
            }
            _ => (*b"en", *b"US"),
        };
        Self {
            language,
            country,
            density: 320,
            orientation: 1,
            touchscreen: 3,
            ..Self::default()
        }
    }

    pub fn diff(&self, other: &Self) -> u32 {
        let mut mask = 0;
        macro_rules! changed {
            ($flag:ident,$($field:ident),+) => {
                if $(self.$field!=other.$field)||+ { mask|=$flag; }
            }
        }
        changed!(MCC, mcc);
        changed!(MNC, mnc);
        changed!(LOCALE, language, country);
        changed!(TOUCHSCREEN, touchscreen);
        changed!(KEYBOARD, keyboard);
        changed!(KEYBOARD_HIDDEN, keys_hidden, nav_hidden);
        changed!(NAVIGATION, navigation);
        changed!(ORIENTATION, orientation);
        changed!(DENSITY, density);
        changed!(SCREEN_SIZE, screen_width_dp, screen_height_dp);
        changed!(VERSION, sdk_version);
        changed!(SCREEN_LAYOUT, screen_size, screen_long);
        changed!(UI_MODE, ui_mode_type, ui_mode_night);
        changed!(SMALLEST_SCREEN_SIZE, smallest_screen_width_dp);
        changed!(LAYOUTDIR, layout_direction);
        changed!(SCREEN_ROUND, screen_round);
        mask
    }
}
