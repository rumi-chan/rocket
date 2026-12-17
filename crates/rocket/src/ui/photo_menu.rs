use super::*;
use crate::photo_export::{Action, PhotoTarget, Session};

#[derive(Default)]
pub(super) struct PhotoMenu {
    pub session: Option<Session>,
    target: Option<PhotoTarget>,
    pub notice: Option<(String, Instant)>,
    busy: bool,
    pub generation: u64,
}
impl PhotoMenu {
    pub fn dismiss(&mut self) {
        self.target = None;
        self.generation = self.generation.wrapping_add(1);
    }
    pub fn reset(&mut self, session: Option<Session>) {
        if let Some(old) = self.session.take() {
            old.cancel();
        }
        self.dismiss();
        self.busy = false;
        self.notice = None;
        self.session = session;
    }
    pub fn accepts(&self, session: &Session) -> bool {
        self.session
            .as_ref()
            .is_some_and(|s| s.same(session) && s.is_active())
    }
    pub fn finish(&mut self, session: Session, result: Result<String, &'static str>) {
        if self.accepts(&session) {
            self.busy = false;
            self.notice = Some((result.unwrap_or_else(str::to_owned), Instant::now()));
        }
    }
    // The same grid slot can display a different moment after a background refresh.
    pub fn show(
        &mut self,
        ui: &mut Ui<'_>,
        response: &cpui::Response,
        uid: &str,
        url: &str,
        video_url: Option<&str>,
    ) -> (bool, Option<Cmd>) {
        if response.secondary_clicked() {
            self.target = Some(PhotoTarget::new(uid, url, video_url));
        }
        let choice = ui.context_menu(response).children(|ui| {
            if self.target.as_ref().is_some_and(|t| t.video_url.is_some())
                && ui.menu_item(tr!("Download video")).clicked()
            {
                Some(Action::DownloadVideo)
            } else if ui.menu_item(tr!("Download photo")).clicked() {
                Some(Action::Download)
            } else if ui.menu_item(tr!("Copy photo")).clicked() {
                Some(Action::Copy)
            } else {
                None
            }
        });
        let Some(choice) = choice else {
            return (false, None);
        };
        let mut cmd = None;
        if let Some(action) = choice
            && let Some(target) = self.target.take()
            && let Some(session) = self.session.clone()
            && session.is_active()
        {
            if self.busy {
                self.notice = Some((
                    tr!("Still processing the previous request").into(),
                    Instant::now(),
                ));
            } else {
                self.busy = true;
                if matches!(action, Action::DownloadVideo) {
                    self.notice = Some((tr!("Downloading video…").into(), Instant::now()));
                }
                cmd = Some(Cmd::Export {
                    target,
                    session,
                    action,
                });
            }
        }
        (true, cmd)
    }
}

#[test]
fn export_target_stable() {
    check_export(false);
    check_export(true);
}
#[cfg(test)]
fn check_export(is_video: bool) {
    struct Preview {
        menu: PhotoMenu,
        uid: &'static str,
        video: Option<&'static str>,
        open: bool,
        cmd: Option<Cmd>,
    }
    impl App for Preview {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            let (_, r) = ui.key(("photo", self.menu.generation), |ui| {
                photo_card(ui).children_with_response(|ui| {
                    ui.text("photo");
                })
            });
            let (open, cmd) = self.menu.show(ui, &r, self.uid, self.uid, self.video);
            self.open = open;
            if cmd.is_some() {
                self.cmd = cmd;
            }
        }
    }
    let mut app = Preview {
        menu: PhotoMenu::default(),
        uid: "a",
        video: is_video.then_some("https://example.org/a.mp4"),
        open: false,
        cmd: None,
    };
    app.menu.reset(Some(Session::new()));
    let mut ctx = cpui::Context::new(cpui::Theme::dark());
    let mut surface = cpui::Offscreen::new(W, H, 1.).unwrap();
    ctx.frame(&mut surface, &mut app);
    ctx.input.pointer = Some((80., 80.));
    ctx.input.secondary = true;
    ctx.frame(&mut surface, &mut app);
    assert!(app.open);
    app.uid = "b";
    app.video = (!is_video).then_some("https://example.org/b.mp4");
    ctx.frame(&mut surface, &mut app);
    ctx.input.pointer = Some((120., 98.));
    ctx.input.pressed = true;
    ctx.input.down = true;
    ctx.frame(&mut surface, &mut app);
    ctx.input.down = false;
    ctx.input.released = true;
    ctx.frame(&mut surface, &mut app);
    let Some(Cmd::Export { target, action, .. }) = app.cmd else {
        panic!("expected download")
    };
    if is_video {
        assert!(matches!(action, Action::DownloadVideo));
        assert_eq!(
            target.video_url.as_deref(),
            Some("https://example.org/a.mp4")
        );
    } else {
        assert!(matches!(action, Action::Download));
        assert!(target.video_url.is_none());
    }
    assert_eq!(target.uid, "a");
    assert_eq!(target.url, "a");
}

#[test]
fn stale_bitmap_session() {
    let mut menu = PhotoMenu::default();
    let old = Session::new();
    menu.reset(Some(old.clone()));
    assert!(menu.accepts(&old));
    menu.reset(Some(Session::new()));
    assert!(!menu.accepts(&old));
    assert!(!old.is_active());
}
