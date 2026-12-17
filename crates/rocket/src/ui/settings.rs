use super::*;
impl RocketApp {
    #[cfg(windows)]
    pub(super) fn set_autostart(&mut self, on: bool) {
        match autostart::set(on) {
            Ok(()) => {
                self.cfg.autostart = on;
                self.cfg.save();
            }
            Err(_) => self.error = Some(tr!("Could not change the Windows startup setting").into()),
        }
        // Show what the registry holds, whichever way that went.
        self.menu.autostart.set_checked(autostart::is_enabled());
    }

    pub(super) fn settings_ui(&mut self, ui: &mut Ui<'_>) {
        #[cfg(windows)]
        if self.alerts.panel {
            self.notification_settings(ui);
            return;
        }
        use crate::i18n::Language;
        let mut language = self.cfg.language;
        let mut stealth = self.cfg.stealth;
        #[cfg(windows)]
        let mut auto = autostart::is_enabled();
        #[cfg(windows)]
        let mut widget = self.widget.enabled();
        let mut logout = false;
        ui.column()
            .w_fill()
            .fill()
            .gap(style::GAP)
            .pt(4)
            .children(|ui| {
                ui.row().w_fill().gap(10).items_center().children(|ui| {
                    ui.image(&crate::icon::tile()).size(32, 32).alt("Rocket");
                    ui.text(tr!("Rocket settings"))
                        .text_size(16)
                        .font_semibold();
                    ui.spacer();
                    ui.text(concat!("v", env!("CARGO_PKG_VERSION")))
                        .muted()
                        .text_size(12);
                });
                let card = ui
                    .column()
                    .w_fill()
                    .gap(14)
                    .p(style::PAD)
                    .rounded(style::R_MENU);
                card.bg(style::CONTAINER)
                    .border(1, style::OUTLINE)
                    .children(|ui| {
                        ui.row().w_fill().gap(6).items_center().children(|ui| {
                            ui.text(tr!("Language"));
                            ui.spacer();
                            for (lang, label) in
                                [(Language::En, "English"), (Language::Vi, "Tiếng Việt")]
                            {
                                let button = ui.button(label).small();
                                let button = if language == lang {
                                    button
                                } else {
                                    button.outline()
                                };
                                if button.clicked() {
                                    language = lang;
                                }
                            }
                        });
                        ui.column().gap(4).children(|ui| {
                            ui.switch(&mut stealth, tr!("Stealth mode"));
                            ui.text(tr!(
                                "View photos and messages without sending read receipts."
                            ))
                            .muted()
                            .text_size(12);
                        });
                        #[cfg(windows)]
                        {
                            ui.row().w_fill().h(1).bg(style::DIVIDER).children(|_| {});
                            ui.switch(&mut auto, tr!("Start with Windows"));
                            ui.row().w_fill().h(1).bg(style::DIVIDER).children(|_| {});
                            ui.switch(&mut widget, tr!("Desktop widget"));
                            if ui
                                .button(tr!("Windows notifications"))
                                .outline()
                                .w_fill()
                                .clicked()
                            {
                                self.alerts.panel = true;
                            }
                        }
                    });
                ui.spacer();
                logout = ui.button(tr!("Sign out")).outline().w_fill().clicked();
            });
        if language != self.cfg.language {
            self.cfg.language = language;
            self.cfg.save();
            language.activate();
            self.menu.open.set_text(tr!("Open"));
            self.menu.logout.set_text(tr!("Sign out"));
            self.menu.quit.set_text(tr!("Exit"));
            #[cfg(windows)]
            {
                self.menu.widget.set_text(tr!("Desktop widget"));
                self.menu.autostart.set_text(tr!("Start with Windows"));
            }
            self.shown_icon = None;
            ui.waker().wake();
        }
        if stealth != self.cfg.stealth {
            self.cfg.stealth = stealth;
            self.cfg.save();
            self.send(Cmd::Stealth(stealth));
        }
        #[cfg(windows)]
        if auto != autostart::is_enabled() {
            self.set_autostart(auto);
        }
        #[cfg(windows)]
        if widget != self.widget.enabled() {
            self.enable_widget(widget);
            ui.waker().wake();
        }
        if logout {
            self.send(Cmd::Logout);
        }
    }
}
