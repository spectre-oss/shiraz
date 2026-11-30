// SPDX-License-Identifier: GPL-3.0-only
//! Freedesktop `.desktop`/icons/MIME/autostart, fallback PNG encoder, macOS `.app`, and Windows Start Menu launchers.

#![forbid(unsafe_code)]

pub mod darwin_bundle;
pub mod error;
pub mod fallback_png;
pub mod install;
pub mod macos_app;
pub mod plist_xml;
pub mod windows_menu;
pub mod xdg;

pub use darwin_bundle::{badged_icon, prepare_app_bundle};
pub use error::{DesktopError, Result};
pub use fallback_png::{
    DEFAULT_FALLBACK_SIZE, convert_image_bytes_to_png, encode_fallback_png,
    extract_launcher_icon_png, write_fallback_png,
};
pub use install::{
    DesktopInstallOptions, DesktopInstallResult, default_applications_dir, desktop_escape_string,
    desktop_exec_quote, install_desktop_app, safe_filename, sanitize_label, uninstall_desktop_app,
    validate_desktop_package,
};
pub use plist_xml::{PlistValue, parse_xml_plist, serialize_xml_plist};
pub use windows_menu::cmd_escape;
pub use xdg::{
    ExecResolver, MimeHandlerPaths, categories_for_package, ensure_mime_apk_handler,
    ensure_mime_apk_handler_with_resolver, escape_desktop_value, remove_desktop_entry,
    sync_autostart_entry, sync_autostart_entry_with_resolver, write_desktop_entry,
    write_desktop_entry_with_resolver,
};
