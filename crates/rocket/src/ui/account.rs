use super::*;
impl RocketApp {
    pub(super) fn account_menu(&mut self, ui: &mut Ui<'_>) {
        let user = self.users.get(self.me()).cloned();
        let name = user.as_ref().map_or(tr!("You"), |u| &u.first_name);
        let avatar = self.avatar_of(user.as_ref());
        let trigger = ui.key(("account", self.photo_menu.generation), |ui| {
            round_press(ui, BAR_H, self.settings, |ui| {
                match &avatar {
                    Some(b) => ui.avatar(name).image(b).size(30),
                    None => ui.avatar(name).size(30),
                };
            })
        });
        ui.tooltip(&trigger, tr!("Account"));
        ui.popover(&trigger)
            .align(Align::Start)
            .w(164)
            .children(|ui| {
                self.scroll_locked = true;
                for (i, label) in [tr!("Settings"), "Profile", tr!("Sign out")]
                    .iter()
                    .enumerate()
                {
                    if menu_row(ui, i == 0 && self.settings, |ui| {
                        ui.text(*label).text_size(13).font_medium();
                    }) {
                        ui.close_popover();
                        match i {
                            0 => self.settings = !self.settings,
                            1 => self.open_profile(),
                            _ => self.send(Cmd::Logout),
                        }
                    }
                }
            });
    }
}
