//! Native Windows toasts. Only opaque, single-use tokens cross the COM boundary.
use std::{
    ffi::c_void,
    sync::{Arc, mpsc},
    thread,
};
use windows::{
    Data::Xml::Dom::XmlDocument,
    UI::Notifications::{
        NotificationSetting, ToastNotification, ToastNotificationManager as Manager,
    },
    Win32::{
        System::{
            Com::*,
            WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
        },
        UI::Notifications::*,
    },
    core::{BOOL, GUID, HSTRING, IUnknown, Interface, PCWSTR, Ref, Result, implement},
};
const APP: &str = "Rocket.Locket.Desktop";
const CLSID: GUID = GUID::from_u128(0x34695634_580e_47e1_8484_d448e71516dc);

pub struct Toast {
    pub token: String,
    pub title: String,
    pub body: String,
    pub reply: bool,
}
pub enum Action {
    Open(String),
    Reply(String, String),
    Failed,
}
type Callback = Arc<dyn Fn(Action) + Send + Sync>;

fn escape(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control() && !matches!(c, '\u{fffe}' | '\u{ffff}'))
        .take(180)
        .collect::<String>()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn xml(t: &Toast) -> String {
    let token = escape(&t.token);
    let actions = if t.reply {
        let reply = escape(tr!("Reply…"));
        let send = escape(tr!("Send"));
        format!(
            r#"<actions><input id="text" type="text" placeHolderContent="{reply}"/><action content="{send}" arguments="reply:{token}" hint-inputId="text" activationType="background"/></actions>"#
        )
    } else {
        String::new()
    };
    format!(
        r#"<toast launch="open:{token}"><visual><binding template="ToastGeneric"><text>{}</text><text>{}</text></binding></visual>{actions}</toast>"#,
        escape(&t.title),
        escape(&t.body)
    )
}

#[implement(INotificationActivationCallback)]
struct Handler(Callback);
impl INotificationActivationCallback_Impl for Handler_Impl {
    fn Activate(
        &self,
        app: &PCWSTR,
        args: &PCWSTR,
        data: *const NOTIFICATION_USER_INPUT_DATA,
        count: u32,
    ) -> Result<()> {
        // COM owns all strings and input records for the duration of this call.
        if app.is_null()
            || args.is_null()
            || unsafe { app.to_string() }.ok().as_deref() != Some(APP)
        {
            return Ok(());
        }
        let args = unsafe { args.to_string() }.unwrap_or_default();
        if let Some(id) = args.strip_prefix("open:") {
            (self.0)(Action::Open(id.into()));
        } else if let Some(id) = args.strip_prefix("reply:")
            && !data.is_null()
            && count == 1
        {
            let entry = unsafe { &*data };
            if !entry.Key.is_null()
                && !entry.Value.is_null()
                && unsafe { entry.Key.to_string() }.ok().as_deref() == Some("text")
            {
                let text = unsafe { entry.Value.to_string() }.unwrap_or_default();
                (self.0)(Action::Reply(id.into(), text.trim().to_owned()));
            }
        }
        Ok(())
    }
}

#[implement(IClassFactory)]
struct Factory(Callback);
impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(
        &self,
        outer: Ref<IUnknown>,
        iid: *const GUID,
        obj: *mut *mut c_void,
    ) -> Result<()> {
        if !outer.is_null() || iid.is_null() || obj.is_null() {
            return Err(windows::core::Error::from(
                windows::Win32::Foundation::E_INVALIDARG,
            ));
        }
        let handler: INotificationActivationCallback = Handler(self.0.clone()).into();
        unsafe { handler.query(iid, obj).ok() }
    }
    fn LockServer(&self, _: BOOL) -> Result<()> {
        Ok(())
    }
}

fn identity() -> std::io::Result<()> {
    use winreg::{RegKey, enums::HKEY_CURRENT_USER};
    let root = RegKey::predef(HKEY_CURRENT_USER);
    let (key, _) = root.create_subkey(format!(r"Software\Classes\AppUserModelId\{APP}"))?;
    key.set_value("DisplayName", &"Rocket")?;
    // The shell needs a stable file path for the app identity, even after a rebuild.
    let icon = crate::config::data_dir().join("rocket.png");
    let png = include_bytes!(concat!(env!("OUT_DIR"), "/rocket.png"));
    if (std::fs::read(&icon).as_deref().ok() == Some(png.as_slice())
        || std::fs::write(&icon, png).is_ok())
        && let Some(path) = icon.to_str()
    {
        let _ = key.set_value("IconUri", &path);
        let _ = key.set_value("IconBackgroundColor", &"0");
    }
    key.set_value("CustomActivator", &format!("{{{CLSID:?}}}"))?;
    Ok(())
}

enum Command {
    Show(Toast),
    Clear,
}
pub struct Service {
    tx: Option<mpsc::SyncSender<Command>>,
    thread: Option<thread::JoinHandle<()>>,
    pub actions: mpsc::Receiver<Action>,
}
impl Service {
    pub fn start(wake: impl Fn() + Send + Sync + 'static) -> Self {
        let (tx, rx) = mpsc::sync_channel(16);
        let (send, actions) = mpsc::channel();
        let cb: Callback = Arc::new(move |a| {
            if send.send(a).is_ok() {
                wake();
            }
        });
        let thread = thread::spawn(move || {
            if let Err(e) = unsafe { RoInitialize(RO_INIT_MULTITHREADED) } {
                crate::log::line(&format!("toast init: {:?}", e.code()));
                cb(Action::Failed);
                return;
            }
            if let Err(e) = run(rx, cb.clone()) {
                crate::log::line(&format!("toast service: {:?}", e.code()));
                cb(Action::Failed);
            }
            unsafe { RoUninitialize() };
        });
        Self {
            tx: Some(tx),
            thread: Some(thread),
            actions,
        }
    }
    pub fn show(&self, t: Toast) -> bool {
        self.tx.as_ref().unwrap().try_send(Command::Show(t)).is_ok()
    }
    pub fn clear(&self) {
        let _ = self.tx.as_ref().unwrap().send(Command::Clear);
    }
}
impl Drop for Service {
    fn drop(&mut self) {
        self.tx.take();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn run(rx: mpsc::Receiver<Command>, cb: Callback) -> Result<()> {
    identity().map_err(|e| {
        windows::core::Error::from(windows::core::HRESULT::from_win32(
            e.raw_os_error().unwrap_or(5) as u32,
        ))
    })?;
    let app = HSTRING::from(APP);
    let notifier = Manager::CreateToastNotifierWithId(&app)?;
    let history = Manager::History()?;
    let factory: IClassFactory = Factory(cb.clone()).into();
    let cookie = unsafe {
        CoRegisterClassObject(&CLSID, &factory, CLSCTX_LOCAL_SERVER, REGCLS_MULTIPLEUSE)
    }?;
    let _ = history.ClearWithId(&app);
    for cmd in rx {
        let Command::Show(t) = cmd else {
            let _ = history.ClearWithId(&app);
            continue;
        };
        if notifier
            .Setting()
            .is_ok_and(|s| s != NotificationSetting::Enabled)
        {
            cb(Action::Failed);
            continue;
        }
        let show = || -> Result<()> {
            let doc = XmlDocument::new()?;
            doc.LoadXml(&HSTRING::from(xml(&t)))?;
            let toast = ToastNotification::CreateToastNotification(&doc)?;
            notifier.Show(&toast)
        };
        if let Err(e) = show() {
            crate::log::line(&format!("toast show: {:?}", e.code()));
            cb(Action::Failed);
        }
    }
    let _ = history.ClearWithId(&app);
    unsafe { CoRevokeClassObject(cookie) }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn escaped_content_cannot_add_actions() {
        let mut t = Toast {
            title: "An & Bình".into(),
            body: "<action/>\0".into(),
            token: "key".into(),
            reply: false,
        };
        let doc = xml(&t);
        assert!(doc.contains("An &amp; Bình") && doc.contains("&lt;action/&gt;"));
        assert!(!doc.contains("<action") && !doc.contains('\0') && !doc.contains("<image"));
        t.reply = true;
        let doc = xml(&t);
        assert!(doc.contains("reply:key") && !doc.contains("<image"));
    }

    #[test]
    #[ignore = "shows a synthetic Windows toast; click the body to open"]
    fn native_open() {
        let svc = Service::start(|| {});
        assert!(svc.show(Toast {
            title: "Rocket · Thử mở thông báo".into(),
            body: "Bấm vào thông báo này để kiểm tra.".into(),
            token: "open-test".into(),
            reply: false,
        }));
        let action = svc
            .actions
            .recv_timeout(std::time::Duration::from_secs(100))
            .unwrap();
        assert!(matches!(action,Action::Open(id) if id=="open-test"));
    }
    #[test]
    #[ignore = "shows a synthetic Windows toast; replies never leave this test"]
    fn native_reply() {
        let svc = Service::start(|| {});
        assert!(svc.show(Toast {
            title: "Rocket · Thử thông báo".into(),
            body: "Nhập OK và bấm Gửi. Chỉ kiểm tra trên máy.".into(),
            token: "demo".into(),
            reply: true,
        }));
        let action = svc
            .actions
            .recv_timeout(std::time::Duration::from_secs(100))
            .unwrap();
        assert!(matches!(action,Action::Reply(id,msg) if id=="demo" && !msg.is_empty()));
    }
}
