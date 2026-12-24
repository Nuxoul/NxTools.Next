use super::super::image_loader::Source;
use super::*;
use gpui_kit::{Modifiers, TestAppContext};

#[test]
fn picture_references_and_html_share_the_document_base() {
    let root = tempfile::tempdir().expect("image directory");
    let path = root.path().join("文档.md");
    let expected = root.path().join("示意 图.png");
    let text = "![内联](示意%20图.png)\n\n![引用][demo]\n\n[demo]: <示意 图.png>\n\n<img alt='示意图' src=\"示意 图.png\" width='120'>\n\n`![代码](no.png)`";
    let (_, index) = document::project(&path, text);
    let local = Source::Local(expected.clone());
    for key in [
        Key::Url("示意%20图.png".into()),
        Key::Url("示意 图.png".into()),
        Key::Reference("demo".into()),
    ] {
        assert_eq!(index.sources.get(&key).map(AsRef::as_ref), Some(&local));
    }
    assert!(!index.sources.contains_key(&Key::Url("no.png".into())));
    assert_eq!(
        source(
            &path,
            url::Url::from_file_path(&expected).expect("URL").as_str()
        ),
        Some(local)
    );
    assert!(source(&path, "file://remote/share/x.png").is_none());
    assert!(source(&path, "javascript:alert(1)").is_none());
    assert!(matches!(
        source(&path, "https://example.invalid/x.png"),
        Some(Source::Remote(_))
    ));
}

#[cfg(windows)]
#[test]
fn windows_picture_paths_decode_the_drive_and_spaces() {
    for uri in [
        "D:/图/first%20image.jpg",
        r"D:\图\first image.jpg",
        "file:///D:/图/first%20image.jpg",
    ] {
        assert_eq!(
            source(Path::new(r"C:\docs\a.md"), uri),
            Some(Source::Local(PathBuf::from(r"D:\图\first image.jpg")))
        );
    }
}

#[test]
fn edits_replace_the_reference_map_and_retire_old_loads() {
    let root = tempfile::tempdir().expect("image root");
    let path = root.path().join("test.md");
    let (_, old) = document::project(&path, "![a][x]\n\n[x]: old.png");
    let (_, new) = document::project(&path, "![a][x]\n\n[x]: new.png");
    let mut media = Media::new(Arc::new(old));
    let prior = media.generation;
    media.replace(Arc::new(new));
    assert_ne!(media.generation, prior);
    assert_eq!(
        media.index.sources[&Key::Reference("x".into())].as_ref(),
        &Source::Local(root.path().join("new.png"))
    );
    assert!(!media.allow_remote);
}

#[gpui_kit::test]
fn rendered_image_opens_zoom_and_does_not_fetch_remote_by_default(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    cx.update(crate::theme::apply_component_theme);
    let dir = tempfile::tempdir().expect("root");
    let file = dir.path().join("image.md");
    image::RgbImage::new(60, 30)
        .save(dir.path().join("local.png"))
        .expect("image");
    std::fs::write(
        &file,
        "![local](local.png)\n\n![remote](https://example.invalid/test.png)",
    )
    .expect("document");
    let (_, surface) = cx.add_window_view(move |window, cx| {
        let reader = cx.new(|cx| {
            let mut reader = Reader::new(None, window, cx);
            reader.add_document(document::read(file).expect("document"), cx);
            reader
        });
        gpui_kit::base::Root::new(reader, window, cx)
    });
    surface.simulate_resize(size(px(1020.), px(720.)));
    for _ in 0..6 {
        surface.run_until_parked();
        surface.refresh().expect("draw");
    }
    assert!(surface.debug_bounds("markdown-remote-images").is_some());
    let bounds = surface
        .debug_bounds("markdown-picture-0")
        .expect("inline image");
    surface.simulate_click(bounds.center(), Modifiers::default());
    surface.run_until_parked();
    surface.refresh().expect("dialog");
    let plus = surface
        .debug_bounds("markdown-zoom-in")
        .expect("zoom control");
    surface.simulate_click(plus.center(), Modifiers::default());
    surface.run_until_parked();
    surface.refresh().expect("zoomed");
    assert!(surface.debug_bounds("markdown-zoom-image").is_some());
}
