//! One app-wide locale shared by the UI, tray, notifications and background workers.
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    En,
    Vi,
}

static VIETNAMESE: AtomicBool = AtomicBool::new(false);

impl Language {
    pub fn activate(self) {
        VIETNAMESE.store(self == Self::Vi, Ordering::Relaxed);
    }
}

pub fn current() -> Language {
    if VIETNAMESE.load(Ordering::Relaxed) {
        Language::Vi
    } else {
        Language::En
    }
}

macro_rules! tr_format {
    ($en:literal, $vi:literal $(, $arg:expr)* $(,)?) => {
        match $crate::i18n::current() {
            $crate::i18n::Language::En => format!($en $(, $arg)*),
            $crate::i18n::Language::Vi => format!($vi $(, $arg)*),
        }
    };
}

// Literal keys keep missing translations a compile error.
macro_rules! catalog {
    ($($en:tt => $vi:literal,)*) => {
        macro_rules! tr {
            $(
                ($en) => { tr!($en, $crate::i18n::current()) };
                ($en, $language:expr) => {
                    match $language {
                        $crate::i18n::Language::En => $en,
                        $crate::i18n::Language::Vi => $vi,
                    }
                };
            )*
        }
    }
}

catalog! {
    "Open" => "Mở",
    "Exit" => "Thoát",
    "Sign out" => "Đăng xuất",
    "Desktop widget" => "Widget trên desktop",
    "Start with Windows" => "Khởi động cùng Windows",
    "Settings" => "Cài đặt",
    "Rocket settings" => "Cài đặt Rocket",
    "Language" => "Ngôn ngữ",
    "Stealth mode" => "Xem lén",
    "View photos and messages without sending read receipts." => "Xem ảnh và tin nhắn mà không báo đã xem.",
    "Could not change the Windows startup setting" => "Không đổi được khởi động cùng Windows",
    "Windows notifications" => "Thông báo Windows",
    "Enable notifications" => "Bật thông báo",
    "Messages, reactions and friend requests while Rocket is running." => "Tin nhắn, cảm xúc và lời mời kết bạn khi Rocket đang chạy.",
    "Show previews and quick replies" => "Hiện nội dung và trả lời nhanh",
    "Names and messages may appear on the lock screen." => "Khi bật, tên và tin nhắn có thể xuất hiện trên màn hình khóa.",
    "Test notification" => "Thử thông báo",
    "Could not show notification. Check Windows settings." => "Không hiện được thông báo. Kiểm tra cài đặt Windows.",
    "Mute notifications by person" => "Tắt thông báo theo người",
    "Could not save notification settings" => "Không lưu được cài đặt thông báo",
    "Windows notifications enabled" => "Thông báo Windows đã bật",
    "You have a new message" => "Bạn có tin nhắn mới",
    "New reaction to your photo" => "Ảnh của bạn có cảm xúc mới",
    "You have a new friend request" => "Bạn có lời mời kết bạn mới",
    "Delivery unconfirmed. Check Chat before sending again." => "Chưa xác nhận gửi được. Hãy kiểm tra Chat trước khi gửi lại.",
    "This photo is no longer in your feed" => "Ảnh không còn trong Feed",
    "Open Friends in Locket to see the request" => "Mở Friends trong Locket để xem lời mời",
    "Reply…" => "Trả lời…",
    "Send" => "Gửi",
    "Back" => "Quay lại",
    "Retry" => "Thử lại",
    "Hide" => "Ẩn",
    "Small" => "Nhỏ",
    "Medium" => "Vừa",
    "Large" => "Lớn",
    "Show photos from" => "Hiển thị ảnh của",
    "Everyone" => "Mọi người",
    "You" => "Bạn",
    "Open photo in Rocket" => "Mở ảnh trong Rocket",
    "Could not attach widget to desktop" => "Không gắn được widget vào desktop",
    "Loading photo…" => "Đang tải ảnh…",
    "No photos yet" => "Chưa có ảnh",
    "No photos" => "Chưa có ảnh nào",
    "Loading…" => "Đang tải…",
    "Load more" => "Tải thêm",
    "First-time setup" => "Thiết lập lần đầu",
    "Enter api_key and project_id in this file, then reopen Rocket:" => "Điền api_key và project_id vào file sau, rồi mở lại Rocket:",
    "Unofficial Locket client" => "Ứng dụng Locket không chính thức",
    "Email or phone number" => "Email hoặc số điện thoại",
    "Password" => "Mật khẩu",
    "Sign in to Locket" => "Đăng nhập Locket",
    "Account" => "Tài khoản",
    "Session expired" => "Phiên đăng nhập đã hết hạn",
    "No network connection" => "Không kết nối được mạng",
    "User" => "Người dùng",
    "just now" => "vừa xong",
    "Activity" => "Hoạt động",
    "✨ Activity" => "✨ Hoạt động",
    "No activity yet" => "Chưa có hoạt động",
    "Loading activity…" => "Đang tải hoạt động…",
    "Retry reactions" => "Thử lại cảm xúc",
    "Retry views" => "Thử lại lượt xem",
    "Seen" => "Đã xem",
    "Seen! ✨" => "Đã xem! ✨",
    "Reacted" => "Đã thả cảm xúc",
    "All" => "Tất cả",
    "All friends" => "Tất cả bạn bè",
    "No friends found" => "Không tìm thấy bạn bè",
    "Search friends" => "Tìm bạn bè",
    "No friends yet" => "Chưa có danh sách bạn bè",
    "No messages yet" => "Chưa có tin nhắn nào",
    "Message..." => "Nhắn tin...",
    "Reply..." => "Trả lời...",
    "photo" => "ảnh",
    "Photo" => "Ảnh",
    "Next photo" => "Ảnh tiếp theo",
    "Previous photo" => "Ảnh trước",
    "Grid" => "Lưới",
    "Photo history" => "Lịch sử ảnh",
    "Download photo" => "Tải ảnh",
    "Download video" => "Tải video",
    "Copy photo" => "Sao chép ảnh",
    "Save photo" => "Lưu ảnh về máy",
    "Still processing the previous request" => "Đang xử lý yêu cầu trước",
    "Downloading video…" => "Đang tải video…",
    "This post has no video" => "Bài này không có video",
    "Could not download or read photo" => "Không tải hoặc đọc được ảnh",
    "Could not read photo" => "Không đọc được ảnh",
    "Could not encode photo" => "Không mã hóa được ảnh",
    "Could not copy photo. Try again." => "Không sao chép được ảnh. Hãy thử lại.",
    "Photo copied" => "Đã sao chép ảnh",
    "Downloads folder not found" => "Không tìm thấy Downloads",
    "Invalid MP4 video" => "Video MP4 không hợp lệ",
    "Could not save video to Downloads" => "Không lưu được video vào Downloads",
    "Could not save photo to Downloads" => "Không lưu được ảnh vào Downloads",
    "Could not process file" => "Không xử lý được tệp",
    "Could not download video" => "Không tải được video",
    "Video exceeds the download limit" => "Video vượt giới hạn tải xuống",
    "Retry video" => "Thử lại video",
    "Pause" => "Tạm dừng",
    "Resume" => "Tiếp tục",
    "Unmute" => "Bật tiếng",
    "Mute" => "Tắt tiếng",
    "Profile photo" => "Ảnh đại diện",
    "Edit profile" => "Chỉnh sửa hồ sơ",
    "Edit" => "Chỉnh sửa",
    "Preview photo locally" => "Xem trước ảnh trên máy",
    "Discard photo" => "Hủy ảnh",
    "Cancel" => "Hủy",
    "Reload profile" => "Tải lại hồ sơ",
    "First name" => "Tên",
    "Last name" => "Họ",
    "Full name" => "Tên và họ",
    "Save name" => "Lưu tên",
    "Enter your first and last name." => "Nhập đủ tên và họ.",
    "Name saved" => "Đã lưu tên",
    "Name change unconfirmed" => "Chưa xác nhận được thay đổi tên",
    "Name not synced. Reopen Profile to check." => "Tên chưa đồng bộ. Mở lại Profile để kiểm tra.",
    "Sent, but could not reload profile" => "Đã gửi, chưa tải lại được hồ sơ",
    "Could not load profile" => "Không tải được hồ sơ",
    "Loading profile…" => "Đang tải hồ sơ…",
    "Locket has limited profile requests. Rocket will retry." => "Locket giới hạn lượt tải hồ sơ. Rocket sẽ tự thử lại.",
    "Retry loading photo" => "Thử tải lại ảnh",
    "Could not load photo · Retry" => "Không tải được ảnh · Thử lại",
    "Could not load photo" => "Không tải được ảnh",
    "Could not read photo. Choose a file up to 10 MB." => "Không đọc được ảnh. Chọn ảnh tối đa 10 MB.",
    "Could not open file picker." => "Không mở được hộp chọn ảnh.",
    "Could not read photo. Max 10 MB and 4096 px per side." => "Không đọc được ảnh. Tối đa 10 MB, 4096 px mỗi chiều.",
    "Could not open webcam. Check camera permissions." => "Không mở được webcam. Kiểm tra quyền camera.",
    "Could not process photo." => "Không xử lý được ảnh.",
    "Could not save photo." => "Không lưu được ảnh.",
    "Saved to Downloads/Rocket" => "Đã lưu vào Downloads/Rocket",
    "Saved to Downloads\\Rocket" => "Đã lưu vào Downloads\\Rocket",
    "Take a photo" => "Chụp ảnh",
    "Take or upload a photo" => "Chụp hoặc đăng ảnh",
    "Choose a photo to post" => "Chọn ảnh từ máy để đăng",
    "Choose a photo" => "Chọn ảnh từ máy",
    "Opening photo…" => "Đang mở ảnh…",
    "Starting webcam…" => "Đang mở webcam…",
    "Processing photo…" => "Đang xử lý ảnh…",
    "3-second timer" => "Hẹn giờ 3 giây",
    "Start webcam" => "Bật webcam",
    "Stop webcam" => "Tắt webcam",
    "Retry webcam" => "Thử lại webcam",
    "Retry webcam or choose a photo" => "Thử lại webcam hoặc chọn ảnh từ máy",
    "Drag to crop · Click → to continue" => "Kéo để căn ảnh · Bấm → để tiếp tục",
    "Drag to crop" => "Kéo để căn ảnh",
    "Adjust crop" => "Căn lại ảnh",
    "Done" => "Xong",
    "Sending…" => "Đang gửi…",
    "Send to…" => "Gửi đến…",
    "Remove photo" => "Bỏ ảnh",
    "Choose recipients" => "Chọn người nhận",
    "Recipients" => "Danh sách người nhận",
    "Photo to send" => "Ảnh sẽ gửi",
    "Add a message" => "Thêm một tin nhắn",
    "Photo posted" => "Đã đăng ảnh",
    "Upload failed. Photo was not posted." => "Không tải được ảnh lên. Chưa đăng ảnh.",
    "Photo uploaded but the server rejected the post." => "Đã tải ảnh lên nhưng server từ chối đăng.",
    "Post unconfirmed. Check Profile before trying again." => "Chưa rõ kết quả. Kiểm tra Profile trước khi gửi lại.",
    "Could not save recent emoji" => "Không lưu được emoji gần đây",
    "Smileys" => "Mặt cười",
    "Gestures" => "Cử chỉ",
    "Hearts" => "Trái tim",
    "Nature" => "Thiên nhiên",
    "Food" => "Đồ ăn",
    "Objects" => "Đồ vật",
    "Symbols" => "Ký hiệu",
    "1 day ago" => "1 ngày trước",
    "1 friend" => "1 người bạn",
    "Send to 1 person" => "Gửi cho 1 người",
}

#[test]
fn settings_labels_follow_language() {
    assert_eq!(tr!("Settings", Language::En), "Settings");
    assert_eq!(tr!("Settings", Language::Vi), "Cài đặt");
    assert_eq!(tr!("Desktop widget", Language::Vi), "Widget trên desktop");
}
