use super::*;

#[test]
fn brand_fits_popup() {
    struct Preview;
    impl App for Preview {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            ui.column()
                .fill()
                .p(style::PAD)
                .justify_center()
                .children(brand_header);
        }
    }
    let mut ctx = cpui::Context::new(style::theme());
    let mut dst = cpui::Offscreen::new(W, 160., 1.).unwrap();
    ctx.frame(&mut dst, &mut Preview);
    let s = dst.snapshot();
    assert!(s.pixels.contains(&0xffffd84d));
    assert!(s.pixels.contains(&0xfffff8e7));
    if let Some(dir) = std::env::var_os("ROCKET_WIDGET_PREVIEW") {
        let pixels: Vec<_> = s
            .pixels
            .iter()
            .flat_map(|v| [(v >> 16) as u8, (v >> 8) as u8, *v as u8])
            .collect();
        image::save_buffer(
            std::path::PathBuf::from(dir).join("brand-header.png"),
            &pixels,
            s.width,
            s.height,
            image::ColorType::Rgb8,
        )
        .unwrap();
    }
}

pub(super) fn brand_header(ui: &mut Ui<'_>) {
    ui.column()
        .w_fill()
        .items_center()
        .gap(6)
        .pb(12)
        .children(|ui| {
            ui.image(&crate::icon::lockup())
                .size(280., 75.36)
                .alt("Rocket");
            ui.text(tr!("Unofficial Locket client"))
                .text_size(12)
                .muted();
        });
}

impl RocketApp {
    pub(super) fn login_ui(&mut self, ui: &mut Ui<'_>) {
        let mut submit = false;
        let Some(f) = self.login.as_mut() else { return };
        ui.column()
            .w_fill()
            .fill()
            .gap(style::GAP)
            .justify_center()
            .children(|ui| {
                brand_header(ui);
                ui.text_input(&mut f.id)
                    .placeholder(tr!("Email or phone number"))
                    .w_fill()
                    .autofocus();
                submit |= ui
                    .text_input(&mut f.password)
                    .placeholder(tr!("Password"))
                    .password()
                    .w_fill()
                    .response()
                    .submitted();
                submit |= ui
                    .button(tr!("Sign in to Locket"))
                    .primary()
                    .w_fill()
                    .loading(f.busy)
                    .clicked();
                if let Some(e) = &f.error {
                    ui.text(e).text_size(12).text_color(style::ERROR);
                }
            });
        if submit && !f.busy && !f.id.trim().is_empty() && !f.password.is_empty() {
            f.busy = true;
            f.error = None;
            let cmd = Cmd::Login {
                id: f.id.trim().to_owned(),
                password: std::mem::take(&mut f.password),
            };
            self.send(cmd);
        }
    }
}
