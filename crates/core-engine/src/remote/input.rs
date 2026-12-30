//! Mouse and keyboard, as if they were used here.

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP,
    KEYEVENTF_UNICODE, MAPVK_VK_TO_VSC, MOUSE_EVENT_FLAGS, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_HWHEEL,
    MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE,
    MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL, MOUSEINPUT,
    MapVirtualKeyW, SendInput,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, IsIconic, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    SW_RESTORE, SetForegroundWindow, ShowWindowAsync,
};

use crate::windows::WindowId;

fn send(inputs: &[INPUT]) {
    // SAFETY: pointer, count and element size describe `inputs`.
    unsafe { SendInput(inputs.len() as u32, inputs.as_ptr(), size_of::<INPUT>() as i32) };
}

fn mouse(dx: i32, dy: i32, data: i32, flags: MOUSE_EVENT_FLAGS) -> INPUT {
    let mi = MOUSEINPUT { dx, dy, mouseData: data as _, dwFlags: flags, ..Default::default() };
    INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi } }
}

fn key(code: u16, is_up: bool) -> INPUT {
    // Arrows and their neighbours are told from the number pad by this.
    let is_extended = matches!(code, 0x21..=0x28 | 0x2C..=0x2E | 0x5B..=0x5D | 0xAD..=0xB7);
    let flags = if is_up { KEYEVENTF_KEYUP } else { 0 } | if is_extended { KEYEVENTF_EXTENDEDKEY } else { 0 };
    // SAFETY: no preconditions. Some programs read only the scan code.
    let scan = unsafe { MapVirtualKeyW(u32::from(code), MAPVK_VK_TO_VSC) } as u16;
    let ki = KEYBDINPUT { wVk: code, wScan: scan, dwFlags: flags, ..Default::default() };
    INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki } }
}

pub fn move_to(x: i32, y: i32) {
    // SAFETY: no preconditions.
    let [left, top, width, height] =
        [SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN]
            .map(|m| i64::from(unsafe { GetSystemMetrics(m) }));
    // The middle of the pixel, in parts of 65536 of all screens together.
    let part = |at: i32, start: i64, size: i64| {
        (((i64::from(at) - start) * 65536 + 32768) / size.max(1)).clamp(0, 65535) as i32
    };
    let flags = MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK;
    send(&[mouse(part(x, left, width), part(y, top, height), 0, flags)]);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Left,
    Right,
    Middle,
}

impl Button {
    pub fn named(name: &str) -> Option<Self> {
        Some(match name {
            "l" => Self::Left,
            "r" => Self::Right,
            "m" => Self::Middle,
            _ => return None,
        })
    }
}

pub fn press(button: Button, is_up: bool) {
    let flags = match (button, is_up) {
        (Button::Left, false) => MOUSEEVENTF_LEFTDOWN,
        (Button::Left, true) => MOUSEEVENTF_LEFTUP,
        (Button::Right, false) => MOUSEEVENTF_RIGHTDOWN,
        (Button::Right, true) => MOUSEEVENTF_RIGHTUP,
        (Button::Middle, false) => MOUSEEVENTF_MIDDLEDOWN,
        (Button::Middle, true) => MOUSEEVENTF_MIDDLEUP,
    };
    send(&[mouse(0, 0, 0, flags)]);
}

/// 120 is one notch; positive is right and down, as on the phone.
pub fn wheel(x: i32, y: i32) {
    if y != 0 {
        send(&[mouse(0, 0, -y, MOUSEEVENTF_WHEEL)]);
    }
    if x != 0 {
        send(&[mouse(0, 0, x, MOUSEEVENTF_HWHEEL)]);
    }
}

/// `ctrl+shift+escape` as key codes. Letters mean the keys, in any language.
pub fn keys(names: &str) -> Option<Vec<u16>> {
    names
        .split('+')
        .map(|name| {
            let mut letters = name.chars();
            if let (Some(c), None) = (letters.next(), letters.next())
                && c.is_ascii_alphanumeric()
            {
                return Some(c.to_ascii_uppercase() as u16);
            }
            if let Some(number) = name.strip_prefix('f').and_then(|n| n.parse::<u16>().ok()) {
                return (1..=24).contains(&number).then_some(0x6F + number);
            }
            Some(match name {
                "ctrl" => 0x11,
                "alt" => 0x12,
                "shift" => 0x10,
                "win" => 0x5B,
                "enter" => 0x0D,
                "escape" => 0x1B,
                "tab" => 0x09,
                "space" => 0x20,
                "backspace" => 0x08,
                "delete" => 0x2E,
                "insert" => 0x2D,
                "home" => 0x24,
                "end" => 0x23,
                "pageup" => 0x21,
                "pagedown" => 0x22,
                "left" => 0x25,
                "up" => 0x26,
                "right" => 0x27,
                "down" => 0x28,
                "menu" => 0x5D,
                "print" => 0x2C,
                "plus" => 0xBB,
                "minus" => 0xBD,
                "mute" => 0xAD,
                "quieter" => 0xAE,
                "louder" => 0xAF,
                "next" => 0xB0,
                "previous" => 0xB1,
                "play" => 0xB3,
                _ => return None,
            })
        })
        .collect()
}

pub fn strike(codes: &[u16]) {
    let down = codes.iter().map(|c| key(*c, false));
    let up = codes.iter().rev().map(|c| key(*c, true));
    send(&down.chain(up).collect::<Vec<_>>());
}

pub fn hold(code: u16, is_up: bool) {
    send(&[key(code, is_up)]);
}

/// Letters of any language, whatever the keyboard is set to.
pub fn write(text: &str) {
    let mut inputs = Vec::new();
    for c in text.chars() {
        let code = match c {
            '\n' => 0x0D,
            '\t' => 0x09,
            c if c.is_control() => continue,
            _ => 0,
        };
        if code != 0 {
            inputs.extend([key(code, false), key(code, true)]);
            continue;
        }
        for unit in c.encode_utf16(&mut [0; 2]) {
            for up in [0, KEYEVENTF_KEYUP] {
                let ki = KEYBDINPUT { wScan: *unit, dwFlags: KEYEVENTF_UNICODE | up, ..Default::default() };
                inputs.push(INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki } });
            }
        }
    }
    // Long texts in portions, so that programs can keep up.
    for part in inputs.chunks(80) {
        send(part);
        if inputs.len() > 80 {
            std::thread::sleep(std::time::Duration::from_millis(8));
        }
    }
}

/// Unlike an ordinary call this also works from the background: Windows lets
/// the program change the window in front that caused the last input.
pub fn bring_to_front(window: WindowId) {
    send(&[mouse(0, 0, 0, 0)]);
    // SAFETY: tolerates stale handles.
    unsafe {
        if IsIconic(window as HWND) != 0 {
            ShowWindowAsync(window as HWND, SW_RESTORE);
        }
        SetForegroundWindow(window as HWND);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_keys() {
        assert_eq!(keys("ctrl+shift+escape"), Some(vec![0x11, 0x10, 0x1B]));
        assert_eq!(keys("ctrl+c"), Some(vec![0x11, 0x43]));
        assert_eq!(
            (keys("f4"), keys("f"), keys("7")),
            (Some(vec![0x73]), Some(vec![0x46]), Some(vec![0x37]))
        );
        for bad in ["", "ctrl+", "f25", "f0", "nothing", "ش"] {
            assert_eq!(keys(bad), None, "{bad}");
        }
    }
}
