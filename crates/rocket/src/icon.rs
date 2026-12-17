//! Shared Rocket mark and tray states. Sweet Lift, variation B.

macro_rules! bitmap {
    ($fn:ident, $name:literal, $w:literal, $h:literal) => {
        pub fn $fn() -> cpui::Bitmap {
            static MARK: std::sync::LazyLock<cpui::Bitmap> = std::sync::LazyLock::new(|| {
                let bytes = include_bytes!(concat!(env!("OUT_DIR"), "/", $name, ".rgba"));
                cpui::Bitmap::from_rgba($w, $h, bytes.as_slice()).expect("Rocket brand asset")
            });
            MARK.clone()
        }
    };
}
bitmap!(logo, "rocket-128", 128, 128);
bitmap!(tile, "rocket-app-icon", 128, 128);
bitmap!(lockup, "rocket-lockup-tagline-dark", 862, 232);

#[cfg(target_os = "macos")]
pub fn light_tray() -> bool {
    false
}

#[cfg(windows)]
pub fn light_tray() -> bool {
    use winreg::{RegKey, enums::HKEY_CURRENT_USER};
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
        .and_then(|k| k.get_value::<u32, _>("SystemUsesLightTheme"))
        .unwrap_or(0)
        != 0
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TrayState {
    Normal,
    Offline,
}

const S: i32 = 32;
const BADGE: (i32, i32, i32) = (22, 22, 10); // centre x, centre y, radius

// 3x5 glyphs, one octal digit per row. 0-9 then '+'.
const GLYPHS: [u16; 11] = [
    0o75557, 0o26222, 0o71747, 0o71717, 0o55711, 0o74717, 0o74757, 0o71111, 0o75757, 0o75717,
    0o02720,
];

pub fn badge_text(unread: u32) -> Option<String> {
    match unread {
        0 => None,
        1..=9 => Some(unread.to_string()),
        _ => Some("9+".into()),
    }
}

/// 32x32 RGBA, row-major.
pub fn icon_rgba(unread: u32, state: TrayState, light: bool) -> Vec<u8> {
    let mut px = if light {
        include_bytes!(concat!(env!("OUT_DIR"), "/rocket-tray-light.rgba"))
    } else {
        include_bytes!(concat!(env!("OUT_DIR"), "/rocket-tray-dark.rgba"))
    }
    .to_vec();
    if state == TrayState::Offline {
        for p in px.as_chunks_mut::<4>().0 {
            p[..3].fill(128);
        }
    }
    let mut put = |x: i32, y: i32, c: [u8; 4]| {
        if (0..S).contains(&x) && (0..S).contains(&y) {
            let i = ((y * S + x) * 4) as usize;
            px[i..i + 4].copy_from_slice(&c);
        }
    };
    let Some(text) = badge_text(unread) else {
        return px;
    };
    let (cx, cy, r) = BADGE;
    for y in cy - r..=cy + r {
        for x in cx - r..=cx + r {
            if (x - cx).pow(2) + (y - cy).pow(2) <= r * r {
                put(x, y, [230, 30, 50, 255]);
            }
        }
    }
    // Glyphs at 2x (6 px wide) with a 1 px gap, centred on the badge.
    let n = text.len() as i32;
    let left = cx - (n * 7 - 1) / 2;
    for (i, ch) in text.chars().enumerate() {
        let g = GLYPHS[ch.to_digit(10).map_or(10, |d| d as usize)];
        let x0 = left + i as i32 * 7;
        for row in 0..5 {
            let bits = (g >> ((4 - row) * 3)) & 0b111;
            for col in 0..3 {
                if bits & (0b100 >> col) != 0 {
                    for (ox, oy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                        put(
                            x0 + col * 2 + ox,
                            cy - 5 + row * 2 + oy,
                            [255, 255, 255, 255],
                        );
                    }
                }
            }
        }
    }
    px
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel(px: &[u8], x: usize, y: usize) -> [u8; 4] {
        let i = (y * S as usize + x) * 4;
        px[i..i + 4].try_into().unwrap()
    }

    #[test]
    fn badge_text_caps_at_nine() {
        assert_eq!(badge_text(0), None);
        assert_eq!(badge_text(3).as_deref(), Some("3"));
        assert_eq!(badge_text(9).as_deref(), Some("9"));
        assert_eq!(badge_text(10).as_deref(), Some("9+"));
    }

    #[test]
    fn icon_has_red_badge_only_when_unread() {
        let base = icon_rgba(0, TrayState::Normal, true);
        assert_eq!(pixel(&base, 0, 0)[3], 0);
        assert_eq!(pixel(&base, 17, 13)[3], 0);
        assert_eq!(pixel(&base, 11, 17), [36, 35, 33, 255]);
        assert_eq!(
            pixel(&icon_rgba(0, TrayState::Normal, false), 11, 17),
            [255; 4]
        );
        let red = [230, 30, 50, 255];
        assert_ne!(pixel(&base, 22, 29), red);
        for n in [3, 12] {
            let badged = icon_rgba(n, TrayState::Normal, true);
            assert_eq!(pixel(&badged, 22, 29), red);
            assert_eq!(pixel(&badged, 17, 10), pixel(&base, 17, 10));
        }
    }

    #[test]
    fn offline_icon_is_gray() {
        let [r, g, b, a] = pixel(&icon_rgba(0, TrayState::Offline, true), 11, 17);
        assert!(r == g && g == b && a == 255);
    }
}
