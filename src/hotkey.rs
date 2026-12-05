use windows::Win32::UI::Input::KeyboardAndMouse::{
    MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN, VK_BACK, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE,
    VK_F1, VK_HOME, VK_INSERT, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SPACE,
    VK_TAB, VK_UP,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hotkey {
    pub modifiers: u32,
    pub vk: u32,
    pub label: String,
}

fn named_key(token: &str) -> Option<u32> {
    let upper = token.to_ascii_uppercase();
    if upper.len() == 1 {
        let c = upper.as_bytes()[0];
        if c.is_ascii_alphabetic() || c.is_ascii_digit() {
            return Some(c as u32);
        }
    }
    if let Some(num) = upper.strip_prefix('F') {
        if let Ok(n) = num.parse::<u32>() {
            if (1..=24).contains(&n) {
                return Some(VK_F1.0 as u32 + n - 1);
            }
        }
    }
    Some(match upper.as_str() {
        "SPACE" => VK_SPACE.0 as u32,
        "TAB" => VK_TAB.0 as u32,
        "ENTER" | "RETURN" => VK_RETURN.0 as u32,
        "BACKSPACE" | "BACK" => VK_BACK.0 as u32,
        "INSERT" | "INS" => VK_INSERT.0 as u32,
        "DELETE" | "DEL" => VK_DELETE.0 as u32,
        "HOME" => VK_HOME.0 as u32,
        "END" => VK_END.0 as u32,
        "PAGEUP" | "PGUP" => VK_PRIOR.0 as u32,
        "PAGEDOWN" | "PGDN" => VK_NEXT.0 as u32,
        "LEFT" => VK_LEFT.0 as u32,
        "RIGHT" => VK_RIGHT.0 as u32,
        "UP" => VK_UP.0 as u32,
        "DOWN" => VK_DOWN.0 as u32,
        "ESC" | "ESCAPE" => VK_ESCAPE.0 as u32,
        _ => return None,
    })
}

fn key_name(vk: u32) -> String {
    if (b'A' as u32..=b'Z' as u32).contains(&vk) || (b'0' as u32..=b'9' as u32).contains(&vk) {
        return char::from_u32(vk).unwrap_or('?').to_string();
    }
    if (VK_F1.0 as u32..=VK_F1.0 as u32 + 23).contains(&vk) {
        return format!("F{}", vk - VK_F1.0 as u32 + 1);
    }
    match vk {
        v if v == VK_SPACE.0 as u32 => "Space".to_string(),
        v if v == VK_TAB.0 as u32 => "Tab".to_string(),
        v if v == VK_RETURN.0 as u32 => "Enter".to_string(),
        v if v == VK_BACK.0 as u32 => "Backspace".to_string(),
        v if v == VK_INSERT.0 as u32 => "Insert".to_string(),
        v if v == VK_DELETE.0 as u32 => "Delete".to_string(),
        v if v == VK_HOME.0 as u32 => "Home".to_string(),
        v if v == VK_END.0 as u32 => "End".to_string(),
        v if v == VK_PRIOR.0 as u32 => "PageUp".to_string(),
        v if v == VK_NEXT.0 as u32 => "PageDown".to_string(),
        v if v == VK_LEFT.0 as u32 => "Left".to_string(),
        v if v == VK_RIGHT.0 as u32 => "Right".to_string(),
        v if v == VK_UP.0 as u32 => "Up".to_string(),
        v if v == VK_DOWN.0 as u32 => "Down".to_string(),
        v if v == VK_ESCAPE.0 as u32 => "Esc".to_string(),
        _ => format!("VK{vk:02X}"),
    }
}

pub fn parse(input: &str) -> Result<Hotkey, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("热键不能为空，例如 Alt+W。".to_string());
    }
    let mut ctrl = false;
    let mut alt = false;
    let mut shift = false;
    let mut win = false;
    let mut vk: Option<u32> = None;

    for raw in trimmed.split('+') {
        let token = raw.trim();
        if token.is_empty() {
            return Err("热键格式无效，例如 Alt+W。".to_string());
        }
        match token.to_ascii_uppercase().as_str() {
            "CTRL" | "CONTROL" => ctrl = true,
            "ALT" => alt = true,
            "SHIFT" => shift = true,
            "WIN" | "WINDOWS" | "SUPER" => win = true,
            _ => {
                if vk.is_some() {
                    return Err("热键只能包含一个普通按键，例如 Alt+W。".to_string());
                }
                vk = Some(
                    named_key(token)
                        .ok_or_else(|| format!("不支持的按键“{token}”。可用 A-Z、0-9、F1-F24 等。"))?,
                );
            }
        }
    }

    let vk = vk.ok_or_else(|| "热键缺少普通按键，例如 Alt+W。".to_string())?;
    if !(ctrl || alt || shift || win) {
        return Err("全局热键至少需要一个修饰键（Ctrl/Alt/Shift/Win）。".to_string());
    }
    if vk == VK_ESCAPE.0 as u32 {
        return Err("Esc 用于取消框选，不能设为查词热键。".to_string());
    }

    let mut modifiers = 0u32;
    let mut parts = Vec::new();
    if ctrl {
        modifiers |= MOD_CONTROL.0;
        parts.push("Ctrl");
    }
    if alt {
        modifiers |= MOD_ALT.0;
        parts.push("Alt");
    }
    if shift {
        modifiers |= MOD_SHIFT.0;
        parts.push("Shift");
    }
    if win {
        modifiers |= MOD_WIN.0;
        parts.push("Win");
    }
    let key = key_name(vk);
    parts.push(&key);

    Ok(Hotkey {
        modifiers,
        vk,
        label: parts.join("+"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_hotkey() {
        let hk = parse("Alt+W").unwrap();
        assert_eq!(hk.modifiers, MOD_ALT.0);
        assert_eq!(hk.vk, b'W' as u32);
        assert_eq!(hk.label, "Alt+W");
    }

    #[test]
    fn order_and_case_normalized() {
        let hk = parse("shift+ctrl+f2").unwrap();
        assert_eq!(hk.label, "Ctrl+Shift+F2");
        assert_eq!(hk.vk, VK_F1.0 as u32 + 1);
    }

    #[test]
    fn requires_modifier_and_key() {
        assert!(parse("W").is_err());
        assert!(parse("Alt+Ctrl").is_err());
        assert!(parse("Alt+W+X").is_err());
        assert!(parse("Alt+Esc").is_err());
    }

    #[test]
    fn supports_named_keys() {
        let hk = parse("Ctrl+Alt+PageUp").unwrap();
        assert_eq!(hk.vk, VK_PRIOR.0 as u32);
        assert_eq!(hk.modifiers, (MOD_CONTROL.0 | MOD_ALT.0));
    }
}
