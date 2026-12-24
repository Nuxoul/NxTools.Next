use std::borrow::Cow;
use std::path::{Path, PathBuf};

use anyhow::Result;
use gpui_kit::{AssetSource, SharedString};

// Official Lucide icons embedded beyond gpui_kit::assets::Assets's default bundle.
gpui_kit::assets::icon_assets!(
    AppIconAssets,
    [
        ArrowDownToLine,
        ArrowUpDown,
        ArrowUpToLine,
        Braces,
        Calculator,
        ClipboardCheck,
        ClipboardClock,
        ClipboardList,
        ClipboardPaste,
        ClipboardType,
        ClipboardX,
        Columns2,
        Download,
        FolderArchive,
        Image,
        LayoutGrid,
        Link,
        Maximize2,
        Minimize2,
        Pencil,
        Pin,
        Repeat,
        RotateCcw,
        RotateCcwClock,
        Rows2,
        ScanSearch,
        ScanText,
        Scissors,
        Sparkles,
        SquareSplitHorizontal,
        Sticker,
        StickyNote,
        Tag,
        Terminal,
        Trash,
        X
    ]
);

pub struct NxToolsAssets;

pub(crate) const SARASA_FONT_LICENSE: &str = include_str!("../assets/fonts/OFL-Sarasa-Gothic.txt");

fn exe_fonts_directory() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()?
        .parent()
        .map(|parent| parent.join("fonts"))
}

fn dev_fonts_directory() -> Option<PathBuf> {
    if cfg!(any(debug_assertions, test)) {
        Some(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("assets")
                .join("fonts"),
        )
    } else {
        None
    }
}

fn read_external_font_from_candidates(
    exe_fonts_dir: Option<&Path>,
    dev_fonts_dir: Option<&Path>,
    file_name: &str,
) -> std::io::Result<Option<Vec<u8>>> {
    for directory in [exe_fonts_dir, dev_fonts_dir].into_iter().flatten() {
        let candidate = directory.join(file_name);
        match std::fs::read(&candidate) {
            Ok(bytes) => return Ok(Some(bytes)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        }
    }
    Ok(None)
}

fn read_external_font_file(file_name: &str) -> std::io::Result<Option<Vec<u8>>> {
    let exe_dir = exe_fonts_directory();
    let dev_dir = dev_fonts_directory();
    read_external_font_from_candidates(exe_dir.as_deref(), dev_dir.as_deref(), file_name)
}

pub(crate) fn register_fonts(cx: &gpui_kit::App) -> Result<()> {
    let correlation = uuid::Uuid::new_v4();
    let started = std::time::Instant::now();
    tracing::info!(event = "desktop.fonts.register.started", correlation_id = %correlation, font_count = 1);
    let bytes = match read_external_font_file("SarasaUiSC-Regular.ttf") {
        Ok(Some(bytes)) => bytes,
        Ok(None) => {
            tracing::warn!(
                event = "desktop.fonts.register.missing",
                correlation_id = %correlation,
                font_file = "SarasaUiSC-Regular.ttf",
                elapsed_ms = started.elapsed().as_millis() as u64
            );
            return Ok(());
        }
        Err(error) => {
            tracing::warn!(
                event = "desktop.fonts.register.read_failed",
                correlation_id = %correlation,
                font_file = "SarasaUiSC-Regular.ttf",
                native_error_code = error.raw_os_error(),
                elapsed_ms = started.elapsed().as_millis() as u64
            );
            return Ok(());
        }
    };
    let result = cx.text_system().add_fonts(vec![Cow::Owned(bytes)]);
    tracing::info!(event = "desktop.fonts.register.finished", correlation_id = %correlation,
        success = result.is_ok(), elapsed_ms = started.elapsed().as_millis() as u64);
    result
}

impl AssetSource for NxToolsAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match path {
            "fonts/SarasaUiSC-Regular.ttf" => {
                match read_external_font_file("SarasaUiSC-Regular.ttf") {
                    Ok(Some(bytes)) => return Ok(Some(Cow::Owned(bytes))),
                    Ok(None) => {
                        tracing::warn!(
                            event = "desktop.assets.font.missing",
                            font_file = "SarasaUiSC-Regular.ttf"
                        );
                        return Ok(None);
                    }
                    Err(error) => {
                        tracing::warn!(
                            event = "desktop.assets.font.read_failed",
                            font_file = "SarasaUiSC-Regular.ttf",
                            native_error_code = error.raw_os_error()
                        );
                        return Err(error.into());
                    }
                }
            }
            "fonts/OFL-Sarasa-Gothic.txt" => {
                match read_external_font_file("OFL-Sarasa-Gothic.txt") {
                    Ok(Some(bytes)) => return Ok(Some(Cow::Owned(bytes))),
                    Ok(None) => {
                        return Ok(Some(Cow::Borrowed(SARASA_FONT_LICENSE.as_bytes())));
                    }
                    Err(error) => {
                        tracing::warn!(
                            event = "desktop.assets.font.read_failed",
                            font_file = "OFL-Sarasa-Gothic.txt",
                            native_error_code = error.raw_os_error()
                        );
                        return Ok(Some(Cow::Borrowed(SARASA_FONT_LICENSE.as_bytes())));
                    }
                }
            }
            _ => {}
        }
        let bytes: Option<&'static [u8]> = match path {
            "caption/minimize.svg" => Some(include_bytes!("../assets/caption/minimize.svg")),
            "caption/maximize.svg" => Some(include_bytes!("../assets/caption/maximize.svg")),
            "caption/restore.svg" => Some(include_bytes!("../assets/caption/restore.svg")),
            "caption/close.svg" => Some(include_bytes!("../assets/caption/close.svg")),
            "brand/nxtools.png" => Some(include_bytes!("../assets/brand/nxtools-32.png")),
            "brand/nxtools-128.png" => Some(include_bytes!("../assets/brand/nxtools-128.png")),
            "brand/about-emblem.svg" => Some(include_bytes!("../assets/brand/about-emblem.svg")),
            "brand/archive.png" => Some(include_bytes!("../assets/brand/nxtools-archive-32.png")),
            //20DIP caption/tree canvases need40source pixels at200%; reuse existing derivatives.
            "brand/nxtools-40.png" => Some(include_bytes!("../assets/brand/nxtools-40.png")),
            "brand/archive-40.png" => {
                Some(include_bytes!("../assets/brand/nxtools-archive-40.png"))
            }
            _ => None,
        };
        match bytes {
            Some(bytes) => Ok(Some(Cow::Borrowed(bytes))),
            None => match AppIconAssets.load(path)? {
                Some(bytes) => Ok(Some(bytes)),
                None => gpui_kit::assets::Assets.load(path),
            },
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = gpui_kit::assets::Assets.list(path)?;
        paths.extend(AppIconAssets.list(path)?);
        use gpui_kit::assets::IconNamed;
        for icon_path in crate::icons::CaptionIcon::ALL
            .iter()
            .map(|icon| icon.path())
            .chain(
                [
                    "brand/nxtools.png",
                    "brand/nxtools-128.png",
                    "brand/about-emblem.svg",
                    "brand/archive.png",
                    "brand/nxtools-40.png",
                    "brand/archive-40.png",
                    "fonts/SarasaUiSC-Regular.ttf",
                    "fonts/OFL-Sarasa-Gothic.txt",
                ]
                .into_iter()
                .map(SharedString::from),
            )
        {
            if icon_path.starts_with(path) && !paths.contains(&icon_path) {
                paths.push(icon_path);
            }
        }
        Ok(paths)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::component::IconNamed;

    use crate::icons::{CaptionIcon, MaterialIcon};

    #[test]
    fn external_sarasa_regular_and_full_license_load_on_demand() {
        let font = NxToolsAssets
            .load("fonts/SarasaUiSC-Regular.ttf")
            .expect("font asset")
            .expect("bundled Regular");
        assert!(
            matches!(font, Cow::Owned(_)),
            "external font bytes must be loaded on demand instead of embedded statically"
        );
        assert_eq!(font.len(), 24_049_996);
        assert_eq!(&font[..4], &[0, 1, 0, 0]);
        let fonts = NxToolsAssets.list("fonts/").expect("font catalog");
        let faces: Vec<&str> = fonts
            .iter()
            .filter(|path| path.ends_with(".ttf"))
            .map(|path| path.as_ref())
            .collect();
        assert_eq!(faces, ["fonts/SarasaUiSC-Regular.ttf"]);
        assert!(SARASA_FONT_LICENSE.contains("Copyright (c) 2015-2025, Renzhi Li"));
        assert!(SARASA_FONT_LICENSE.contains("SIL Open Font License v1.1"));
        assert!(SARASA_FONT_LICENSE.contains("OTHER DEALINGS IN THE FONT SOFTWARE."));
    }

    #[test]
    fn external_font_loader_prefers_exe_dir_falls_back_to_dev_and_handles_missing() {
        let temp = std::env::temp_dir().join(format!("nxtools-font-test-{}", uuid::Uuid::new_v4()));
        let exe_fonts = temp.join("exe_fonts");
        let dev_fonts = temp.join("dev_fonts");
        std::fs::create_dir_all(&exe_fonts).expect("create exe fonts dir");
        std::fs::create_dir_all(&dev_fonts).expect("create dev fonts dir");

        let missing = read_external_font_from_candidates(
            Some(&exe_fonts),
            Some(&dev_fonts),
            "SarasaUiSC-Regular.ttf",
        )
        .expect("missing file should not error");
        assert!(missing.is_none());

        std::fs::write(dev_fonts.join("SarasaUiSC-Regular.ttf"), b"dev-font")
            .expect("write dev font");
        let from_dev = read_external_font_from_candidates(
            Some(&exe_fonts),
            Some(&dev_fonts),
            "SarasaUiSC-Regular.ttf",
        )
        .expect("dev fallback read")
        .expect("dev font bytes");
        assert_eq!(from_dev, b"dev-font");

        std::fs::write(exe_fonts.join("SarasaUiSC-Regular.ttf"), b"exe-font")
            .expect("write exe font");
        let from_exe = read_external_font_from_candidates(
            Some(&exe_fonts),
            Some(&dev_fonts),
            "SarasaUiSC-Regular.ttf",
        )
        .expect("exe dir read")
        .expect("exe font bytes");
        assert_eq!(from_exe, b"exe-font");

        let _ = std::fs::remove_dir_all(&temp);
    }

    #[gpui_kit::test]
    fn bundled_sarasa_registration_uses_the_existing_text_system(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        cx.update(|cx| register_fonts(cx).expect("register external bundled Regular"));
    }

    #[test]
    fn kit_assets_are_available_and_unified_on_lucide() {
        for path in [
            "icons/search.svg",
            "icons/chevron-down.svg",
            "icons/close.svg",
            "icons/check.svg",
            "icons/chevron-right.svg",
            "icons/circle-x.svg",
        ] {
            assert!(
                NxToolsAssets.load(path).expect("Kit asset load").is_some(),
                "missing Kit Lucide asset {path}"
            );
        }
        let paths = NxToolsAssets.list("icons/").expect("Lucide icon catalog");
        assert!(paths.contains(&SharedString::from("icons/search.svg")));
        assert!(paths.contains(&SharedString::from("icons/sticker.svg")));
        assert_eq!(
            NxToolsAssets.load("icons/check.svg").expect("lucide check"),
            gpui_kit::assets::Assets
                .load("icons/check.svg")
                .expect("official kit check")
        );
    }
    #[test]
    fn download_neutral_file_fallback_is_embedded() {
        let path = gpui_kit::component::IconName::File.path();
        let bytes = NxToolsAssets
            .load(path.as_ref())
            .expect("load official file fallback")
            .expect("official file fallback is embedded");
        assert!(!bytes.is_empty());

        for icon in [
            gpui_kit::assets::IconName::Link,
            gpui_kit::assets::IconName::Play,
            gpui_kit::assets::IconName::Pause,
            gpui_kit::assets::IconName::RefreshCw,
            gpui_kit::assets::IconName::ArrowUp,
            gpui_kit::assets::IconName::ArrowDown,
            gpui_kit::assets::IconName::ArrowUpToLine,
            gpui_kit::assets::IconName::ArrowDownToLine,
        ] {
            let path = icon.path();
            assert!(
                NxToolsAssets
                    .load(path.as_ref())
                    .expect("load download toolbar icon")
                    .is_some(),
                "missing embedded download toolbar icon: {path}"
            );
        }
    }

    #[test]
    fn clipboard_toolbar_and_navigation_icons_are_embedded() {
        for icon in [
            gpui_kit::assets::IconName::Search,
            gpui_kit::assets::IconName::ClipboardClock,
            gpui_kit::assets::IconName::Star,
            gpui_kit::assets::IconName::Sticker,
            gpui_kit::assets::IconName::SquareSplitHorizontal,
            gpui_kit::assets::IconName::Columns2,
            gpui_kit::assets::IconName::Rows2,
            gpui_kit::assets::IconName::Pin,
            gpui_kit::assets::IconName::Ellipsis,
            gpui_kit::assets::IconName::FileText,
            gpui_kit::assets::IconName::Image,
            gpui_kit::assets::IconName::Folder,
            gpui_kit::assets::IconName::Link,
            gpui_kit::assets::IconName::ClipboardX,
            gpui_kit::assets::IconName::ClipboardCheck,
            gpui_kit::assets::IconName::ClipboardType,
            gpui_kit::assets::IconName::Tag,
            gpui_kit::assets::IconName::StickyNote,
            gpui_kit::assets::IconName::Scissors,
            gpui_kit::assets::IconName::Minimize2,
            gpui_kit::assets::IconName::Maximize2,
            gpui_kit::assets::IconName::ScanText,
            gpui_kit::assets::IconName::ClipboardList,
            gpui_kit::assets::IconName::Sparkles,
            gpui_kit::assets::IconName::ArrowUpDown,
            gpui_kit::assets::IconName::Repeat,
            gpui_kit::assets::IconName::RotateCcw,
        ] {
            let path = icon.path();
            let bytes = NxToolsAssets
                .load(path.as_ref())
                .expect("load clipboard icon")
                .unwrap_or_else(|| panic!("missing embedded clipboard icon: {path}"));
            assert!(!bytes.is_empty(), "empty embedded clipboard icon: {path}");
        }
    }

    #[test]
    fn all_registered_icons_are_embedded() {
        for &icon in MaterialIcon::ALL {
            let path = icon.path();
            assert!(
                path.starts_with("icons/"),
                "all UI icons must resolve to bundled Lucide assets: {path}"
            );
            let bytes = NxToolsAssets
                .load(path.as_ref())
                .expect("load embedded Lucide icon")
                .unwrap_or_else(|| panic!("missing embedded Lucide icon: {path}"));
            let svg = std::str::from_utf8(bytes.as_ref()).expect("Lucide icon is UTF-8 SVG");
            assert!(
                svg.contains("stroke=\"currentColor\""),
                "Lucide icon must inherit semantic stroke color: {path}"
            );
        }

        for &icon in CaptionIcon::ALL {
            let path = icon.path();
            let bytes = NxToolsAssets
                .load(path.as_ref())
                .expect("load embedded caption icon")
                .unwrap_or_else(|| panic!("missing embedded caption icon: {path}"));
            let svg = std::str::from_utf8(bytes.as_ref()).expect("caption icon is UTF-8 SVG");
            assert!(
                svg.contains("fill=\"currentColor\""),
                "caption icon must inherit semantic text color: {path}"
            );
        }

        for alias in [
            "icons/check.svg",
            "icons/chevron-right.svg",
            "icons/circle-x.svg",
            "brand/nxtools.png",
            "brand/archive.png",
        ] {
            assert!(
                NxToolsAssets
                    .load(alias)
                    .expect("load icon alias")
                    .is_some()
            );
        }
    }
}
