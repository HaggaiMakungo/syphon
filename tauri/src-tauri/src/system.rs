//! What Syphon asks of Windows itself: the shortcuts that work from anywhere, starting at sign-in,
//! and the link on the clipboard.

use std::sync::mpsc::{Receiver, Sender};
use std::sync::Mutex;
use windows::Win32::Foundation::{HGLOBAL, LPARAM, WPARAM};
use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT};
use windows::Win32::UI::WindowsAndMessaging::{GetMessageW, PeekMessageW, PostThreadMessageW, MSG, PM_NOREMOVE, WM_APP, WM_HOTKEY};
use winreg::RegKey;

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const NAME: &str = "Syphon";

/// The two shortcuts, in this order wherever they are listed.
pub const DEFAULTS: [&str; 2] = ["Ctrl+Alt+D", "Ctrl+Alt+F"];

/// A shortcut as Windows wants it, from text such as `Ctrl+Alt+D`. It needs Ctrl or Alt, so that
/// ordinary typing is never taken.
pub fn parse(text: &str) -> Option<(HOT_KEY_MODIFIERS, u32)> {
    let mut parts: Vec<&str> = text.split('+').collect();
    let key = parts.pop()?;
    let mut held = HOT_KEY_MODIFIERS(0);
    for part in parts {
        let one = match part {
            "Ctrl" => MOD_CONTROL,
            "Alt" => MOD_ALT,
            "Shift" => MOD_SHIFT,
            _ => return None,
        };
        if held.0 & one.0 != 0 {
            return None;
        }
        held |= one;
    }
    let code = match key.as_bytes() {
        [c] if c.is_ascii_uppercase() || c.is_ascii_digit() => u32::from(*c),
        // F1 is 0x70.
        [b'F', ..] => 0x6F + key[1..].parse::<u32>().ok().filter(|n| (1..=12).contains(n))?,
        _ => return None,
    };
    (held.0 & (MOD_CONTROL.0 | MOD_ALT.0) != 0).then_some((held, code))
}

/// The thread the shortcuts are registered to, which hears them being pressed.
pub struct Hotkeys {
    thread: u32,
    asks: Mutex<Sender<Ask>>,
}

/// The shortcuts to hold from now on, and where to say which of them Windows would not give.
type Ask = ([Option<String>; 2], Sender<[bool; 2]>);

impl Hotkeys {
    pub fn start(pressed: impl Fn(usize) + Send + 'static) -> Option<Self> {
        let (asks, waiting): (Sender<Ask>, Receiver<Ask>) = std::sync::mpsc::channel();
        let (ready, id) = std::sync::mpsc::channel();
        std::thread::spawn(move || unsafe {
            let mut message = MSG::default();
            // Makes the queue, so a request posted at once is not lost.
            let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
            let _ = ready.send(GetCurrentThreadId());
            while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                if message.message == WM_HOTKEY {
                    pressed(message.wParam.0);
                    continue;
                }
                while let Ok((keys, reply)) = waiting.try_recv() {
                    let mut taken = [false; 2];
                    for (i, key) in keys.iter().enumerate() {
                        let _ = UnregisterHotKey(None, i as i32);
                        if let Some((held, code)) = key.as_deref().and_then(parse) {
                            taken[i] = RegisterHotKey(None, i as i32, held | MOD_NOREPEAT, code).is_err();
                        }
                    }
                    let _ = reply.send(taken);
                }
            }
        });
        Some(Self { thread: id.recv().ok()?, asks: Mutex::new(asks) })
    }

    /// Takes these in place of those held before; `None` holds nothing. Says which are in use elsewhere.
    pub fn hold(&self, keys: [Option<String>; 2]) -> [bool; 2] {
        let (reply, answer) = std::sync::mpsc::channel();
        let asks = self.asks.lock().unwrap_or_else(|e| e.into_inner());
        if asks.send((keys, reply)).is_err() || unsafe { PostThreadMessageW(self.thread, WM_APP, WPARAM(0), LPARAM(0)) }.is_err() {
            return [true; 2];
        }
        answer.recv_timeout(std::time::Duration::from_secs(2)).unwrap_or([true; 2])
    }
}

/// What starts Syphon at sign-in: the C# app's value, so turning it on replaces that one.
fn command(program: &str) -> String {
    format!("\"{program}\" --startup")
}

/// Whether this copy is the one Windows starts.
pub fn starts_with_windows(user: &RegKey, program: &str) -> bool {
    user.open_subkey(RUN).and_then(|key| key.get_value::<String, _>(NAME)).is_ok_and(|value| value.eq_ignore_ascii_case(&command(program)))
}

pub fn set_start_with_windows(user: &RegKey, program: &str, on: bool) -> std::io::Result<()> {
    let (key, _) = user.create_subkey(RUN)?;
    if on {
        return key.set_value(NAME, &command(program));
    }
    match key.delete_value(NAME) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// The clipboard's text, when it is a single link.
pub fn copied_link() -> Option<String> {
    const UNICODE_TEXT: u32 = 13;
    let text = unsafe {
        OpenClipboard(None).ok()?;
        let text = GetClipboardData(UNICODE_TEXT).ok().and_then(|data| {
            let memory = HGLOBAL(data.0);
            let start = GlobalLock(memory) as *const u16;
            if start.is_null() {
                return None;
            }
            let all = std::slice::from_raw_parts(start, GlobalSize(memory) / 2);
            let end = all.iter().position(|c| *c == 0).unwrap_or(all.len());
            let text = String::from_utf16_lossy(&all[..end.min(4096)]);
            let _ = GlobalUnlock(memory);
            Some(text)
        });
        let _ = CloseClipboard();
        text?
    };
    link(&text)
}

/// The same test the Add window makes.
fn link(text: &str) -> Option<String> {
    let text = text.trim();
    let lower = text.to_ascii_lowercase();
    let rest = ["http://", "https://", "www."].iter().find_map(|start| lower.strip_prefix(start))?;
    (!rest.is_empty() && !text.contains(char::is_whitespace)).then(|| text.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shortcut_needs_ctrl_or_alt_and_one_key() {
        assert_eq!(parse("Ctrl+Alt+D"), Some((MOD_CONTROL | MOD_ALT, u32::from(b'D'))));
        assert_eq!(parse("Alt+Shift+F12"), Some((MOD_ALT | MOD_SHIFT, 0x7B)));
        assert_eq!(parse("Ctrl+F"), Some((MOD_CONTROL, u32::from(b'F'))));
        for bad in ["", "D", "Shift+D", "Ctrl+", "Ctrl+Ctrl+D", "Ctrl+F13", "Ctrl+d", "Win+D", "Ctrl+Alt"] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn only_a_link_is_taken_from_the_clipboard() {
        assert_eq!(link("  https://example.com/a.zip\r\n").as_deref(), Some("https://example.com/a.zip"));
        assert_eq!(link("www.example.com").as_deref(), Some("www.example.com"));
        for bad in ["", "hello", "https://", "see https://example.com", "https://a.com b"] {
            assert_eq!(link(bad), None, "{bad}");
        }
    }

    #[test]
    fn starting_with_windows_is_written_and_taken_back() {
        let dir = std::env::temp_dir().join(format!("syphon-run-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        // A registry file of the test's own, not this computer's.
        let user = RegKey::load_app_key(dir.join("user.dat"), false).unwrap();
        let program = r"C:\Apps\Syphon\syphon.exe";
        assert!(!starts_with_windows(&user, program));
        set_start_with_windows(&user, program, false).unwrap();
        set_start_with_windows(&user, program, true).unwrap();
        assert!(starts_with_windows(&user, program));
        assert!(!starts_with_windows(&user, r"C:\Elsewhere\syphon.exe"));
        set_start_with_windows(&user, program, false).unwrap();
        assert!(!starts_with_windows(&user, program));
        drop(user);
        let _ = std::fs::remove_dir_all(dir);
    }
}
