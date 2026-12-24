use std::path::Path;

use gpui_kit::SharedString;
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::IconNamed;

pub(crate) fn shell_icon_path_is_renderable(path: &Path) -> bool {
    path.is_file()
        && path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("png"))
        && imagesize::size(path)
            .is_ok_and(|dimensions| dimensions.width > 0 && dimensions.height > 0)
}

#[cfg(test)]
pub(crate) const ONE_PIXEL_PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x04, 0x00, 0x00, 0x00, 0xb5, 0x1c, 0x0c,
    0x02, 0x00, 0x00, 0x00, 0x0b, 0x49, 0x44, 0x41, 0x54, 0x78, 0xda, 0x63, 0x64, 0xf8, 0x0f, 0x00,
    0x01, 0x05, 0x01, 0x01, 0x27, 0x18, 0xe3, 0x66, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44,
    0xae, 0x42, 0x60, 0x82,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptionIcon {
    Minimize,
    Maximize,
    Restore,
    Close,
}

impl IconNamed for CaptionIcon {
    fn path(self) -> SharedString {
        match self {
            Self::Minimize => "caption/minimize.svg",
            Self::Maximize => "caption/maximize.svg",
            Self::Restore => "caption/restore.svg",
            Self::Close => "caption/close.svg",
        }
        .into()
    }
}

impl CaptionIcon {
    pub(crate) const ALL: &'static [Self] =
        &[Self::Minimize, Self::Maximize, Self::Restore, Self::Close];
}

macro_rules! app_icons {
    ($( $variant:ident => $lucide:ident ),+ $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum MaterialIcon {
            $( $variant, )+
        }

        impl MaterialIcon {
            #[cfg(test)]
            pub(crate) const ALL: &'static [Self] = &[
                $( Self::$variant, )+
            ];

            pub(crate) const fn lucide(self) -> LucideIcon {
                match self {
                    $( Self::$variant => LucideIcon::$lucide, )+
                }
            }
        }

        impl From<MaterialIcon> for LucideIcon {
            fn from(icon: MaterialIcon) -> Self {
                icon.lucide()
            }
        }

        impl IconNamed for MaterialIcon {
            fn path(self) -> SharedString {
                self.lucide().path()
            }
        }
    };
}

app_icons! {
    Calculate => Calculator,
    DataObject => Braces,
    Language => Globe,
    Terminal => Terminal,
    Dashboard => LayoutGrid,
    Star => Star,
    TextFields => FileText,
    Image => Image,
    Folder => Folder,
    FolderFilled => FolderClosed,
    FolderZip => FolderArchive,
    Add => Plus,
    Edit => Pencil,
    Keep => Pin,
    Delete => Trash,
    ArrowUpward => ArrowUp,
    Undo => Undo2,
    OpenInFull => Maximize2,
    Search => Search,
    Settings => Settings,
    History => RotateCcwClock,
    ManageSearch => ScanSearch,
    OpenInNew => ExternalLink,
    Download => Download,
    ContentCopy => Copy,
    ContentPaste => ClipboardPaste,
    Check => Check,
    Close => X,
    Info => Info,
    ProgressActivity => LoaderCircle,
    CalendarMonth => Calendar,
    ExpandMore => ChevronDown,
    ExpandLess => ChevronUp,
    ChevronLeft => ChevronLeft,
    ChevronRight => ChevronRight,
    Cancel => CircleX,
}
