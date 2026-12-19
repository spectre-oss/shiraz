// SPDX-License-Identifier: GPL-3.0-only
//! Input control command parsing, validation, SDL key mapping, and safe input file writing.

use std::fs::OpenOptions;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Maximum number of queued input lines per running session (matches `go-server`).
pub const MAX_INPUT_COMMANDS: usize = 90_000;

/// Maximum byte size of the live input file (matches `go-server`: 7 MiB).
pub const MAX_INPUT_FILE_BYTES: u64 = 7 * 1024 * 1024;

/// Maximum byte length of a single text command payload.
pub const MAX_TEXT_BYTES: usize = 30;

/// Incoming JSON control command over the WebRTC `"control"` data channel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ControlCommand {
    pub action: String,
    #[serde(default)]
    pub x: f64,
    #[serde(default)]
    pub y: f64,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub key: String,
}

/// Errors produced when validating or writing a control command.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ControlError {
    #[error("invalid touch coordinates")]
    InvalidTouchCoordinates,
    #[error("text must be 1–30 bytes without control characters")]
    InvalidText,
    #[error("unsupported key")]
    UnsupportedKey,
    #[error("unknown input action")]
    UnknownAction,
    #[error("input must be a regular file")]
    NotRegularFile,
    #[error("input file limit reached")]
    InputFileLimitReached,
    #[error("input I/O error: {0}")]
    Io(String),
}

/// Map a browser `KeyboardEvent.code` to the SDL key name expected by Shiraz.
pub fn sdl_key(code: &str) -> Option<&'static str> {
    if code.len() == 4
        && let Some(rest) = code.strip_prefix("Key")
        && rest.len() == 1
        && rest.as_bytes()[0].is_ascii_uppercase()
    {
        return match rest.as_bytes()[0] {
            b'A' => Some("A"),
            b'B' => Some("B"),
            b'C' => Some("C"),
            b'D' => Some("D"),
            b'E' => Some("E"),
            b'F' => Some("F"),
            b'G' => Some("G"),
            b'H' => Some("H"),
            b'I' => Some("I"),
            b'J' => Some("J"),
            b'K' => Some("K"),
            b'L' => Some("L"),
            b'M' => Some("M"),
            b'N' => Some("N"),
            b'O' => Some("O"),
            b'P' => Some("P"),
            b'Q' => Some("Q"),
            b'R' => Some("R"),
            b'S' => Some("S"),
            b'T' => Some("T"),
            b'U' => Some("U"),
            b'V' => Some("V"),
            b'W' => Some("W"),
            b'X' => Some("X"),
            b'Y' => Some("Y"),
            b'Z' => Some("Z"),
            _ => None,
        };
    }
    if code.len() == 6
        && let Some(rest) = code.strip_prefix("Digit")
        && rest.len() == 1
        && rest.as_bytes()[0].is_ascii_digit()
    {
        return match rest.as_bytes()[0] {
            b'0' => Some("0"),
            b'1' => Some("1"),
            b'2' => Some("2"),
            b'3' => Some("3"),
            b'4' => Some("4"),
            b'5' => Some("5"),
            b'6' => Some("6"),
            b'7' => Some("7"),
            b'8' => Some("8"),
            b'9' => Some("9"),
            _ => None,
        };
    }
    match code {
        "Escape" => Some("Escape"),
        "Enter" => Some("Return"),
        "NumpadEnter" => Some("Keypad Enter"),
        "Backspace" => Some("Backspace"),
        "Delete" => Some("Delete"),
        "Space" => Some("Space"),
        "Tab" => Some("Tab"),
        "ArrowLeft" => Some("Left"),
        "ArrowRight" => Some("Right"),
        "ArrowUp" => Some("Up"),
        "ArrowDown" => Some("Down"),
        "Home" => Some("Home"),
        "End" => Some("End"),
        "PageUp" => Some("PageUp"),
        "PageDown" => Some("PageDown"),
        "ShiftLeft" => Some("Left Shift"),
        "ShiftRight" => Some("Right Shift"),
        "ControlLeft" => Some("Left Ctrl"),
        "ControlRight" => Some("Right Ctrl"),
        "AltLeft" => Some("Left Alt"),
        "AltRight" => Some("Right Alt"),
        "Minus" => Some("-"),
        "Equal" => Some("="),
        "BracketLeft" => Some("["),
        "BracketRight" => Some("]"),
        "Backslash" => Some("\\"),
        "Semicolon" => Some(";"),
        "Quote" => Some("'"),
        "Comma" => Some(","),
        "Period" => Some("."),
        "Slash" => Some("/"),
        "Backquote" => Some("`"),
        _ => None,
    }
}

/// Quote a string compatibly with Go's `strconv.Quote`.
fn go_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c if c.is_ascii_control() => {
                use std::fmt::Write as _;
                let _ = write!(out, "\\x{:02x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Validate a [`ControlCommand`] and format it as Shiraz live-input lines.
///
/// Mirrors every action case from `go-server/main.go`'s `sendInput`:
/// `fingerdown`, `fingermove`, `fingerup`, `tab`, `back`, `text`, `enter`,
/// `keydown`, `keyup`, `portrait`, `landscape`, and `stop`.
pub fn format_input_line(cmd: &ControlCommand) -> Result<String, ControlError> {
    match cmd.action.as_str() {
        "fingerdown" | "fingermove" | "fingerup" => {
            if !cmd.x.is_finite()
                || !cmd.y.is_finite()
                || !(0.0..=1.0).contains(&cmd.x)
                || !(0.0..=1.0).contains(&cmd.y)
            {
                return Err(ControlError::InvalidTouchCoordinates);
            }
            Ok(format!("{} 0 {:.6} {:.6} 1\n", cmd.action, cmd.x, cmd.y))
        }
        "tab" => Ok("keydown \"Tab\"\nkeyup \"Tab\"\n".to_string()),
        "back" => Ok("keydown \"Escape\"\nkeyup \"Escape\"\n".to_string()),
        "text" => {
            if cmd.text.is_empty()
                || cmd.text.len() > MAX_TEXT_BYTES
                || cmd.text.chars().any(char::is_control)
            {
                return Err(ControlError::InvalidText);
            }
            Ok(format!("text {}\n", go_quote(&cmd.text)))
        }
        "enter" => Ok("keydown \"Return\"\nkeyup \"Return\"\n".to_string()),
        "keydown" | "keyup" => {
            let key = sdl_key(&cmd.key).ok_or(ControlError::UnsupportedKey)?;
            Ok(format!("{} {}\n", cmd.action, go_quote(key)))
        }
        "portrait" => Ok("resize 360 640\n".to_string()),
        "landscape" => Ok("resize 640 360\n".to_string()),
        "stop" => Ok("close\n".to_string()),
        _ => Err(ControlError::UnknownAction),
    }
}

/// Safely append formatted input line(s) to a regular file without following symlinks.
///
/// Returns the number of newline-delimited commands written.
pub fn append_input_line(path: &Path, line: &str) -> Result<usize, ControlError> {
    let mut file = OpenOptions::new()
        .append(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|e| ControlError::Io(e.to_string()))?;

    let meta = file
        .metadata()
        .map_err(|e| ControlError::Io(e.to_string()))?;
    if !meta.file_type().is_file() {
        return Err(ControlError::NotRegularFile);
    }
    let next_len = meta.len().saturating_add(line.len() as u64);
    if next_len > MAX_INPUT_FILE_BYTES {
        return Err(ControlError::InputFileLimitReached);
    }
    file.write_all(line.as_bytes())
        .map_err(|e| ControlError::Io(e.to_string()))?;
    Ok(line.bytes().filter(|&b| b == b'\n').count())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn cmd(action: &str) -> ControlCommand {
        ControlCommand {
            action: action.to_string(),
            x: 0.0,
            y: 0.0,
            text: String::new(),
            key: String::new(),
        }
    }

    #[test]
    fn finger_actions_and_bounds() {
        for action in ["fingerdown", "fingermove", "fingerup"] {
            let mut c = cmd(action);
            c.x = 0.25;
            c.y = 0.75;
            assert_eq!(
                format_input_line(&c).unwrap(),
                format!("{action} 0 0.250000 0.750000 1\n")
            );

            c.x = 0.0;
            c.y = 1.0;
            assert!(format_input_line(&c).is_ok());

            for (bad_x, bad_y) in [
                (-0.01, 0.5),
                (1.01, 0.5),
                (0.5, -0.1),
                (0.5, 1.5),
                (f64::NAN, 0.5),
                (0.5, f64::INFINITY),
                (f64::NEG_INFINITY, 0.5),
            ] {
                c.x = bad_x;
                c.y = bad_y;
                assert_eq!(
                    format_input_line(&c),
                    Err(ControlError::InvalidTouchCoordinates)
                );
            }
        }
    }

    #[test]
    fn navigation_orientation_and_stop() {
        assert_eq!(
            format_input_line(&cmd("tab")).unwrap(),
            "keydown \"Tab\"\nkeyup \"Tab\"\n"
        );
        assert_eq!(
            format_input_line(&cmd("back")).unwrap(),
            "keydown \"Escape\"\nkeyup \"Escape\"\n"
        );
        assert_eq!(
            format_input_line(&cmd("enter")).unwrap(),
            "keydown \"Return\"\nkeyup \"Return\"\n"
        );
        assert_eq!(
            format_input_line(&cmd("portrait")).unwrap(),
            "resize 360 640\n"
        );
        assert_eq!(
            format_input_line(&cmd("landscape")).unwrap(),
            "resize 640 360\n"
        );
        assert_eq!(format_input_line(&cmd("stop")).unwrap(), "close\n");
        assert_eq!(
            format_input_line(&cmd("bogus")),
            Err(ControlError::UnknownAction)
        );
    }

    #[test]
    fn text_validation_and_quoting() {
        let mut c = cmd("text");
        c.text = "hello \"world\"\\!".to_string();
        assert_eq!(
            format_input_line(&c).unwrap(),
            "text \"hello \\\"world\\\"\\\\!\"\n"
        );

        // Exactly 30 bytes succeeds.
        c.text = "a".repeat(30);
        assert!(format_input_line(&c).is_ok());

        // Empty, >30 bytes, or control chars rejected.
        for bad in [
            "",
            &"a".repeat(31),
            "hi\n",
            "hi\r",
            "hi\0",
            "hi\t",
            "hi\x1b",
            "hi\x7f",
        ] {
            c.text = bad.to_string();
            assert_eq!(format_input_line(&c), Err(ControlError::InvalidText));
        }
    }

    #[test]
    fn all_sdl_key_mappings() {
        for letter in b'A'..=b'Z' {
            let code = format!("Key{}", letter as char);
            let expected = (letter as char).to_string();
            assert_eq!(sdl_key(&code), Some(expected.as_str()));
        }
        for digit in b'0'..=b'9' {
            let code = format!("Digit{}", digit as char);
            let expected = (digit as char).to_string();
            assert_eq!(sdl_key(&code), Some(expected.as_str()));
        }
        let table = [
            ("Escape", "Escape"),
            ("Enter", "Return"),
            ("NumpadEnter", "Keypad Enter"),
            ("Backspace", "Backspace"),
            ("Delete", "Delete"),
            ("Space", "Space"),
            ("Tab", "Tab"),
            ("ArrowLeft", "Left"),
            ("ArrowRight", "Right"),
            ("ArrowUp", "Up"),
            ("ArrowDown", "Down"),
            ("Home", "Home"),
            ("End", "End"),
            ("PageUp", "PageUp"),
            ("PageDown", "PageDown"),
            ("ShiftLeft", "Left Shift"),
            ("ShiftRight", "Right Shift"),
            ("ControlLeft", "Left Ctrl"),
            ("ControlRight", "Right Ctrl"),
            ("AltLeft", "Left Alt"),
            ("AltRight", "Right Alt"),
            ("Minus", "-"),
            ("Equal", "="),
            ("BracketLeft", "["),
            ("BracketRight", "]"),
            ("Backslash", "\\"),
            ("Semicolon", ";"),
            ("Quote", "'"),
            ("Comma", ","),
            ("Period", "."),
            ("Slash", "/"),
            ("Backquote", "`"),
        ];
        for (code, expected) in table {
            assert_eq!(sdl_key(code), Some(expected));
            let mut down = cmd("keydown");
            down.key = code.to_string();
            assert_eq!(
                format_input_line(&down).unwrap(),
                format!("keydown {}\n", go_quote(expected))
            );
            let mut up = cmd("keyup");
            up.key = code.to_string();
            assert_eq!(
                format_input_line(&up).unwrap(),
                format!("keyup {}\n", go_quote(expected))
            );
        }
        assert_eq!(sdl_key("Keya"), None);
        assert_eq!(sdl_key("Digit10"), None);
        assert_eq!(sdl_key("F1"), None);
        let mut unsupported = cmd("keydown");
        unsupported.key = "F1".to_string();
        assert_eq!(
            format_input_line(&unsupported),
            Err(ControlError::UnsupportedKey)
        );
    }

    #[test]
    fn append_input_line_refuses_symlink_and_writes_regular() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("input.txt");
        let link = dir.path().join("link.txt");
        std::fs::write(&target, "").unwrap();
        symlink(&target, &link).unwrap();

        assert!(append_input_line(&link, "close\n").is_err());
        let n = append_input_line(&target, "keydown \"Tab\"\nkeyup \"Tab\"\n").unwrap();
        assert_eq!(n, 2);
        assert_eq!(
            std::fs::read_to_string(&target).unwrap(),
            "keydown \"Tab\"\nkeyup \"Tab\"\n"
        );
    }
}
