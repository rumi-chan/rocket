use super::*;

fn sample(id: &str, user: &str, age: i64) -> Moment {
    Moment {
        uid: id.into(),
        user: user.into(),
        date_ms: now_ms() - 60000 * age,
        thumbnail_url: "test".into(),
        caption: Some("Ghé Đà Lạt một chiều tháng mười hai".into()),
        video_url: Some("test".into()),
        group_id: None,
    }
}

#[test]
fn newest_visible_photo_respects_widget_filter() {
    let rows = [
        sample("a", "Mai", 1),
        sample("b", "Anh", 0),
        sample("c", "Mai", 2),
    ];
    let deleted = HashSet::from(["a".into()]);
    assert_eq!(latest(rows.iter(), None, &deleted).unwrap().uid, "b");
    assert_eq!(latest(rows.iter(), Some("Mai"), &deleted).unwrap().uid, "c");
    assert!(latest(rows.iter(), Some("unknown"), &deleted).is_none());
    assert!(!PopupOrigin::Widget.clears_badge(true));
}

#[test]
fn switching_author_cancels_old_requests_and_preferences_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("widget.json");
    let first = RequestKey::new(crate::photo_export::Session::new(), None);
    let mut widget = Widget {
        path: Some(file.clone()),
        request: Some(first.clone()),
        ..Default::default()
    };
    widget.clear();
    assert!(!first.active());
    widget.history(first, Some(vec![sample("a", "Mai", 0)]));
    assert!(widget.extra.is_empty());
    widget.prefs = Preferences {
        enabled: true,
        side: 220,
        author: Some("Mai".into()),
        position: Some((-200, 100)),
    };
    widget.save();
    let prefs: Preferences = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
    assert!(prefs == widget.prefs);
    assert_eq!(Preferences::default().side(), 284.);
    assert!(!Preferences::default().enabled);
}

#[test]
fn card_hit_regions_at_all_sizes() {
    struct Preview {
        m: Moment,
        b: cpui::Bitmap,
        a: Action,
    }
    impl App for Preview {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            let action = card(ui, "Minh Anh", None, Some(&self.m), Some(&self.b), "", 9);
            // cpui can rebuild the frame after consuming a click.
            self.a.open |= action.open;
            self.a.settings |= action.settings;
            self.a.drag = action.drag;
        }
    }
    let mut preview = Preview {
        m: sample("m", "u", 3),
        b: cpui::Bitmap::from_rgba(4, 4, [118, 153, 169, 255].repeat(16)).unwrap(),
        a: Action::default(),
    };
    for side in SIZES.map(f32::from) {
        let mut ctx = cpui::Context::new(style::theme());
        let mut dst = cpui::Offscreen::new_transparent(side, side + BAR, 1.).unwrap();
        ctx.frame(&mut dst, &mut preview);
        let s = dst.snapshot();
        assert_eq!(s.pixels[0] >> 24, 0, "rounded corner");
        assert_eq!(
            s.pixels[(side as usize / 2) * (s.width as usize + 1)] >> 24,
            255
        );
        assert!(s.pixels.contains(&0xffffd84d), "unread badge");
        if let Some(dir) = std::env::var_os("ROCKET_WIDGET_PREVIEW") {
            let pixels: Vec<_> = s
                .pixels
                .iter()
                .flat_map(|v| [(v >> 16) as u8, (v >> 8) as u8, *v as u8, (v >> 24) as u8])
                .collect();
            image::save_buffer(
                PathBuf::from(dir).join(format!("widget-{side}.png")),
                &pixels,
                s.width,
                s.height,
                image::ColorType::Rgba8,
            )
            .unwrap();
        }
        for (x, y, open, drag, settings) in [
            (50., 60., true, false, false),
            (side / 2., side + BAR / 2., false, true, false),
        ] {
            preview.a = Action::default();
            ctx.input.pointer = Some((x, y));
            ctx.input.pressed = true;
            ctx.input.down = true;
            ctx.frame(&mut dst, &mut preview);
            assert_eq!(preview.a.drag, drag);
            ctx.input.down = false;
            ctx.input.released = true;
            ctx.frame(&mut dst, &mut preview);
            assert_eq!((preview.a.open, preview.a.settings), (open, settings));
        }
        preview.a = Action::default();
        ctx.input.pointer = Some((50., 60.));
        ctx.input.secondary = true;
        ctx.frame(&mut dst, &mut preview);
        assert!(preview.a.settings && !preview.a.open);
    }
}
