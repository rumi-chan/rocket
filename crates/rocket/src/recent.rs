use std::{
    fs, io,
    path::{Path, PathBuf},
};
/// Reactions one click away, then the rest in the picker.
const QUICK: [&str; 3] = ["❤️", "😂", "🔥"];
/// The picker's tabs: (label, emoji separated by spaces). The first emoji is the tab's face.
pub(crate) fn emoji_tabs() -> [(&'static str, &'static str); 8] {
    [
        (
            tr!("Smileys"),
            "😀 😃 😄 😁 😆 😅 🤣 😂 🙂 🙃 😉 😊 😇 🥰 😍 🤩 😘 😗 😚 😙 🥲 😋 😛 😜 🤪 😝 🤑 🤗 \
         🤭 🤫 🤔 🤐 🤨 😐 😑 😶 😏 😒 🙄 😬 😌 😔 😪 🤤 😴 😷 🤒 🤕 🤢 🤮 🥵 🥶 🥴 😵 🤯 🤠 \
         🥳 😎 🤓 🧐 😕 😟 🙁 😮 😯 😲 😳 🥺 🥹 😦 😧 😨 😰 😥 😢 😭 😱 😖 😣 😞 😓 😩 😫 🥱 \
         😤 😡 😠 🤬 😈 👿 💀 💩 🤡 👻 👽 🤖 😺 😸 😹 😻 😼 😽 🙀 😿 😾",
        ),
        (
            tr!("Gestures"),
            "👋 🤚 🖐️ ✋ 🖖 👌 🤌 🤏 ✌️ 🤞 🫰 🤟 🤘 🤙 👈 👉 👆 👇 ☝️ 👍 👎 ✊ 👊 🤛 🤜 👏 🙌 🫶 \
         👐 🤲 🤝 🙏 💪 🫡 🫣 🫠 🙈 🙉 🙊 👀 💋",
        ),
        (
            tr!("Hearts"),
            "❤️ 🧡 💛 💚 💙 💜 🤎 🖤 🤍 🩷 🩵 🩶 💔 ❣️ 💕 💞 💓 💗 💖 💘 💝 💟 ❤️‍🔥 ❤️‍🩹 💯 💢 💥 💫 \
         💦 💨 🔥 ✨ 🌟 ⭐ 💤 💬 💭",
        ),
        (
            tr!("Nature"),
            "🐶 🐱 🐭 🐹 🐰 🦊 🐻 🐼 🐨 🐯 🦁 🐮 🐷 🐸 🐵 🐔 🐧 🐦 🐤 🦆 🦉 🦄 🐝 🦋 🐌 🐞 🐢 🐍 \
         🐙 🦀 🐠 🐬 🐳 🦈 🐘 🦒 🐕 🐈 🌸 🌹 🌻 🌷 🌱 🌿 🍀 🍁 🌈 ☀️ 🌙 ⛅ ❄️ 🌊",
        ),
        (
            tr!("Food"),
            "🍔 🍟 🍕 🌭 🌮 🍜 🍲 🍣 🍱 🍙 🍚 🍤 🍞 🧀 🍳 🥓 🍎 🍊 🍋 🍌 🍉 🍇 🍓 🍒 🍑 🥭 🍍 🥥 \
         🥑 🍅 🌽 🌶️ 🥕 🍦 🍩 🍪 🎂 🍰 🧁 🍫 🍬 🍭 🍮 ☕ 🧋 🍵 🥤 🍺 🍻 🥂 🍷",
        ),
        (
            tr!("Activity"),
            "⚽ 🏀 🏈 ⚾ 🎾 🏐 🏓 🏸 🥊 🎯 🎮 🎲 🧩 🎨 🎬 🎤 🎧 🎸 🎹 🥁 🎉 🎊 🎈 🎁 🎀 🏆 🥇 🎓 \
         🧸 🪄 🎆 🎇 🏃 💃 🕺 🧘 🏊 🚴",
        ),
        (
            tr!("Objects"),
            "💡 📱 💻 ⌚ 📷 📸 🎥 📺 🔦 📚 📖 ✏️ 📝 📌 📎 ✂️ 🔑 🔒 💰 💸 💎 🛍️ 🎒 👓 🕶️ 👑 💄 💍 \
         👟 👗 👕 🧢 ☂️ 🚗 🚕 🚌 🏍️ 🚲 ✈️ 🚀 🏠 🏫 🏖️ 🏔️ 🗼 🌃",
        ),
        (
            tr!("Symbols"),
            "✅ ❌ ❓ ❗ ‼️ ⁉️ 🆗 🆒 🆕 🆙 🔝 ♻️ ⚠️ 🚫 ➕ ➖ ✔️ 🔴 🟠 🟡 🟢 🔵 🟣 ⚫ ⚪ 🎵 🎶 💲 \
         ©️ ®️ ™️ 📍 ⏰ ⌛",
        ),
    ]
}

pub fn defaults() -> Vec<String> {
    QUICK.map(String::from).to_vec()
}
fn path(dir: &Path, uid: &str) -> PathBuf {
    let key: String = uid.bytes().map(|b| format!("{b:02x}")).collect();
    dir.join(format!("recent-{key}.json"))
}
pub fn load(dir: &Path, uid: &str) -> Vec<String> {
    let stored: Vec<String> = fs::read(path(dir, uid))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let mut items = Vec::new();
    for emoji in stored
        .into_iter()
        .filter(|e| {
            emoji_tabs()
                .iter()
                .any(|(_, tab)| tab.split_whitespace().any(|x| x == e))
        })
        .chain(defaults())
    {
        if !items.contains(&emoji) {
            items.push(emoji);
        }
        if items.len() == 3 {
            break;
        }
    }
    items
}
pub fn record(items: &mut Vec<String>, emoji: &str) {
    items.retain(|e| e != emoji);
    items.insert(0, emoji.to_owned());
    items.truncate(3);
}
pub fn save(dir: &Path, uid: &str, items: &[String]) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    fs::write(path(dir, uid), serde_json::to_vec(items)?)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recent_order() {
        let mut items = defaults();
        for e in ["🔥", "😍", "😍"] {
            record(&mut items, e);
        }
        assert_eq!(items, ["😍", "🔥", "❤️"]);
    }
    #[test]
    fn recent_roundtrip() {
        let dir = std::env::temp_dir().join(format!("rocket-recent-{}", std::process::id()));
        let mut items = defaults();
        record(&mut items, "❤️‍🔥");
        save(&dir, "A", &items).unwrap();
        assert_eq!(load(&dir, "A"), items);
        assert_eq!(load(&dir, "a"), defaults());
        std::fs::write(path(&dir, "A"), "broken").unwrap();
        assert_eq!(load(&dir, "A"), defaults());
        save(&dir, "A", &["junk".into(), "🔥".into(), "🔥".into()]).unwrap();
        assert_eq!(load(&dir, "A"), ["🔥", "❤️", "😂"]);
        std::fs::remove_file(path(&dir, "A")).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
