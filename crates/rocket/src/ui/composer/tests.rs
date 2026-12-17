use super::*;

#[test]
fn transparent_pixels_cannot_leak_into_jpeg() {
    for side in [64, 1024] {
        let render = |hidden| {
            let pixels = image::RgbaImage::from_fn(side, side, |x, _| {
                if x < side / 2 {
                    image::Rgba([hidden, 0, 0, 0])
                } else {
                    image::Rgba([255, 255, 255, 128])
                }
            });
            encode(&DynamicImage::ImageRgba8(pixels), (0, 0, side))
                .unwrap()
                .1
        };
        let jpeg = render(255);
        assert!(jpeg == render(0), "hidden RGB changed the {side}px export");
        let decoded = decode_gallery(&jpeg).unwrap().into_rgb8();
        for (x, expected) in [(8, [36u8, 35, 33]), (decoded.width() - 8, [146, 145, 144])] {
            let rgb = decoded.get_pixel(x, 8).0;
            assert!(
                rgb.into_iter()
                    .zip(expected)
                    .all(|(a, b)| a.abs_diff(b) <= 3),
                "{rgb:?}"
            );
        }
    }
}

#[test]
fn zoom_clamps_and_jpeg_is_square() {
    let img = DynamicImage::new_rgb8(2048, 1024);
    let mut center = (-100., 3000.);
    assert_eq!(square(&img, &mut center, 2.), (0, 512, 512));
    let (_, jpeg) = encode(&img, (512, 0, 1024)).unwrap();
    let photo = decode_gallery(&jpeg).unwrap();
    assert_eq!((photo.width(), photo.height()), (1020, 1020));
    assert!(decode_gallery(b"invalid").is_none());
}

#[derive(Default)]
struct MockApp {
    camera_tx: Option<std::sync::mpsc::SyncSender<(DynamicImage, cpui::Bitmap)>>,
    submissions: Vec<Photo>,
    c: Composer,
    users: HashMap<String, User>,
    ids: Vec<String>,
}
impl App for MockApp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.column()
            .fill()
            .p(style::PAD)
            .gap(style::GAP)
            .bg(style::SURFACE)
            .children(|ui| {
                if let Some(photo) = self.c.render(
                    ui,
                    &People {
                        users: &self.users,
                        ids: &self.ids,
                        me: "me",
                        avatars: HashMap::new(),
                        session: None,
                    },
                    || {
                        let (camera, tx) = webcam::Camera::fixture(DynamicImage::new_rgba8(16, 16));
                        self.camera_tx = Some(tx);
                        Some(camera)
                    },
                ) {
                    self.submissions.push(photo);
                }
            });
    }
}
#[test]
fn camera_opens_directly_and_resumes_after_cancelled_picker() {
    let mut app = MockApp::default();
    app.c.open = true;
    let mut ctx = cpui::Context::new(style::theme());
    let mut target = cpui::Offscreen::new(W, H, 1.).unwrap();
    ctx.frame(&mut target, &mut app);
    assert!(app.c.camera.is_some());
    assert_eq!(app.c.live_zoom, 1.);
    ctx.frame(&mut target, &mut app);
    ctx.input.pointer = Some((58., 442.));
    (ctx.input.pressed, ctx.input.down) = (true, true);
    ctx.frame(&mut target, &mut app);
    (ctx.input.released, ctx.input.down) = (true, false);
    let (id, _) = ctx
        .frame(&mut target, &mut app)
        .file_dialog
        .expect("upload button should open the picker");
    assert!(app.c.picking && app.c.camera.is_none());
    ctx.input.file_dialog = Some((id, vec![]));
    ctx.frame(&mut target, &mut app);
    assert!(!app.c.picking && app.c.camera.is_some());
    ctx.input.pointer = Some((32., 32.));
    (ctx.input.pressed, ctx.input.down) = (true, true);
    ctx.frame(&mut target, &mut app);
    (ctx.input.released, ctx.input.down) = (true, false);
    ctx.frame(&mut target, &mut app);
    assert!(!app.c.open && app.c.camera.is_none());
    assert!(app.submissions.is_empty());
}

#[test]
fn disconnected_camera_still_allows_file_upload_without_auto_retry() {
    let mut app = MockApp::default();
    app.c.open = true;
    let mut ctx = cpui::Context::new(style::theme());
    let mut target = cpui::Offscreen::new(W, H, 1.).unwrap();
    ctx.frame(&mut target, &mut app);
    app.camera_tx = None;
    ctx.frame(&mut target, &mut app);
    ctx.frame(&mut target, &mut app);
    assert!(app.c.error.is_some() && app.c.camera.is_none());
    ctx.input.pointer = Some((58., 442.));
    (ctx.input.pressed, ctx.input.down) = (true, true);
    ctx.frame(&mut target, &mut app);
    (ctx.input.released, ctx.input.down) = (true, false);
    let (id, _) = ctx.frame(&mut target, &mut app).file_dialog.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.png");
    DynamicImage::new_rgb8(16, 16).save(&path).unwrap();
    ctx.input.file_dialog = Some((id, vec![path]));
    let deadline = Instant::now() + Duration::from_secs(3);
    while app.c.preview.is_none() {
        ctx.frame(&mut target, &mut app);
        assert!(app.c.camera.is_none() && app.c.error.is_none());
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(app.c.gallery && app.submissions.is_empty());
}

#[test]
fn crop_and_select_recipients_before_explicit_submission() {
    let mut app = MockApp::default();
    let mut ctx = cpui::Context::new(style::theme());
    let mut target = cpui::Offscreen::new(W, H, 1.).unwrap();
    let img = std::env::var("ROCKET_TEST_IMAGE")
        .ok()
        .map(|path| {
            image::open(path)
                .unwrap()
                .resize_exact(256, 256, FilterType::Triangle)
        })
        .unwrap_or_else(|| {
            DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
                256,
                256,
                image::Rgb([75, 116, 142]),
            ))
        });
    app.c.preview = encode(&img, (0, 0, 256));
    app.c.source = Some(Arc::new(img));
    app.c.center = (128., 128.);
    app.c.zoom = 1.;
    app.c.requested = Some((0, 0, 256));
    app.c.caption = "Một ngày đẹp trời".into();
    for i in 0..15 {
        let id = i.to_string();
        app.ids.push(id.clone());
        app.users.insert(
            id.clone(),
            User {
                uid: id.clone(),
                first_name: ["Minh Anh", "Hoàng Nam", "Linh Chi", "Tú"][i % 4].into(),
                last_name: "Nguyễn".into(),
                username: Some(format!("an{id}")),
                profile_picture_url: None,
            },
        );
    }
    let draft = std::mem::take(&mut app.c);
    app.c.open = true;
    for (list, page) in [(false, "camera"), (true, "friends")] {
        app.c.list = list;
        ctx.frame(&mut target, &mut app);
        ctx.frame(&mut target, &mut app);
        snapshot(&target, page);
    }
    app.c.list = false;
    let (cam, _sender) = webcam::Camera::fixture((**draft.source.as_ref().unwrap()).clone());
    app.c.camera = Some(cam);
    app.c.live_zoom = 1.;
    app.c.timer = true;
    ctx.frame(&mut target, &mut app);
    ctx.frame(&mut target, &mut app);
    snapshot(&target, "webcam");
    app.c.live_zoom = 2.;
    ctx.input.pointer = Some((190., 442.));
    (ctx.input.pressed, ctx.input.down) = (true, true);
    ctx.frame(&mut target, &mut app);
    (ctx.input.released, ctx.input.down) = (true, false);
    ctx.frame(&mut target, &mut app);
    assert!(app.c.deadline.is_some());
    assert!(app.c.camera.is_some());
    app.c.deadline = Some(Instant::now());
    ctx.frame(&mut target, &mut app);
    assert!(app.c.camera.is_none());
    assert_eq!(app.c.zoom, 2.);
    assert!(app.c.source.is_some());
    app.c = draft;
    app.c.selected.insert("stale".into());
    for (page, button) in [(false, "Choose recipients"), (true, "Send to 1 person")] {
        assert_eq!(app.c.choosing, page);
        ctx.frame(&mut target, &mut app);
        ctx.frame(&mut target, &mut app);
        if page {
            assert!(app.c.selected.is_empty());
            ctx.input.pointer = Some((119., 460.));
            (ctx.input.pressed, ctx.input.down) = (true, true);
            ctx.frame(&mut target, &mut app);
            (ctx.input.released, ctx.input.down) = (true, false);
            ctx.frame(&mut target, &mut app);
            ctx.input.pointer = None;
            ctx.frame(&mut target, &mut app);
        }
        snapshot(&target, if page { "send" } else { "crop" });
        assert!(app.submissions.is_empty());
        let bounds = ctx
            .accessibility()
            .nodes
            .iter()
            .find(|(_, n)| n.label() == Some(button))
            .unwrap()
            .1
            .bounds()
            .unwrap();
        assert!(bounds.y1 <= f64::from(H));
        ctx.input.pointer = Some((
            ((bounds.x0 + bounds.x1) / 2.) as f32,
            ((bounds.y0 + bounds.y1) / 2.) as f32,
        ));
        (ctx.input.pressed, ctx.input.down) = (true, true);
        ctx.frame(&mut target, &mut app);
        (ctx.input.released, ctx.input.down) = (true, false);
        ctx.frame(&mut target, &mut app);
    }
    assert_eq!(app.submissions.len(), 1);
    assert_eq!(app.submissions[0].recipients, ["0"]);
    assert_eq!(app.submissions[0].caption, app.c.caption);
    assert_eq!(app.submissions[0].jpeg, app.c.preview.as_ref().unwrap().1);
    assert_eq!(app.c.selected, HashSet::from(["0".into()]));
}
fn snapshot(target: &cpui::Offscreen, page: &str) {
    if let Ok(dir) = std::env::var("ROCKET_TEST_PREVIEW") {
        let snap = target.snapshot();
        let bytes: Vec<_> = snap
            .pixels
            .iter()
            .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8])
            .collect();
        image::save_buffer(
            format!("{dir}/composer-{page}.png"),
            &bytes,
            W as u32,
            H as u32,
            image::ColorType::Rgb8,
        )
        .unwrap();
    }
}
