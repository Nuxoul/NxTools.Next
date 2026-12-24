//! Emoji (embedded Twemoji 17.0.3 SVGs), Unicode Symbols, and Grouped Image/Meme Library.
//!
//! Adapted directly from QcClip (`src/emoji.rs`, `src/symbols.rs`,
//! `src/windows/main/state/emoji.rs`, `src/windows/main/components/emoji_picker.rs`,
//! `src/windows/main/components/symbol_picker.rs`, and `gallery_picker.rs`).
//!
//! Memory lifecycle:
//! - Emoji & Symbol catalogs are lazily parsed on first open of the Materials view (`OnceLock`).
//! - Twemoji SVG maps (`twemoji.json.zst`, CC BY 4.0) are lazily decompressed on a background
//!   thread only while the Emoji view is active, rasterized on demand via GPUI's `SvgRenderer`,
//!   and evicted (`cx.drop_image`) immediately when leaving the Materials view or hiding the panel.

use std::collections::{HashMap, HashSet};
use std::io::Read as _;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use flate2::read::GzDecoder;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Selectable as _, Sizable as _};
use gpui_kit::{
    AnyElement, App, Context, Entity, ObjectFit, RenderImage, ScrollHandle, Task, Window, div, img,
    prelude::*, px,
};

use crate::clipboard::image_library::{ImageLibraryGroup, ImageLibraryImage, ImageLibraryService};
use crate::icons::MaterialIcon;
use crate::theme::Theme;
use crate::ui::metrics::{CONTROL_HEIGHT_COMPACT, RADIUS_CONTROL};
use crate::ui::typography::{TEXT_BODY, TEXT_LABEL, TEXT_META, TEXT_PAGE_TITLE};

const EMOJI_TEST_GZ: &[u8] = include_bytes!("../../assets/clipboard-materials/emoji-test.txt.gz");
const ANNOTATIONS_ZH_GZ: &[u8] =
    include_bytes!("../../assets/clipboard-materials/annotations-zh.xml.gz");
const UNICODE_DATA_GZ: &[u8] =
    include_bytes!("../../assets/clipboard-materials/UnicodeData.txt.gz");
const TWEMOJI_ZST: &[u8] = include_bytes!("../../assets/clipboard-materials/twemoji.json.zst");

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum MaterialsSubTab {
    #[default]
    Emoji,
    Symbols,
    Gallery,
}

impl MaterialsSubTab {
    pub(crate) const ALL: [Self; 3] = [Self::Emoji, Self::Symbols, Self::Gallery];

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Emoji => "Emoji",
            Self::Symbols => "符号",
            Self::Gallery => "图库",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
#[repr(u32)]
pub(crate) enum EmojiCategoryId {
    #[default]
    Recent,
    SmileysEmotion,
    PeopleBody,
    AnimalsNature,
    FoodDrink,
    TravelPlaces,
    Activities,
    Objects,
    Symbols,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct EmojiCategoryDef {
    pub(crate) id: EmojiCategoryId,
    pub(crate) label: &'static str,
    pub(crate) short: &'static str,
}

pub(crate) const EMOJI_CATEGORIES: &[EmojiCategoryDef] = &[
    EmojiCategoryDef {
        id: EmojiCategoryId::Recent,
        label: "最近使用",
        short: "近",
    },
    EmojiCategoryDef {
        id: EmojiCategoryId::SmileysEmotion,
        label: "表情与情感",
        short: "笑",
    },
    EmojiCategoryDef {
        id: EmojiCategoryId::PeopleBody,
        label: "人物与手势",
        short: "人",
    },
    EmojiCategoryDef {
        id: EmojiCategoryId::AnimalsNature,
        label: "动物与自然",
        short: "物",
    },
    EmojiCategoryDef {
        id: EmojiCategoryId::FoodDrink,
        label: "美食与饮品",
        short: "食",
    },
    EmojiCategoryDef {
        id: EmojiCategoryId::TravelPlaces,
        label: "旅行与地点",
        short: "旅",
    },
    EmojiCategoryDef {
        id: EmojiCategoryId::Activities,
        label: "活动与运动",
        short: "动",
    },
    EmojiCategoryDef {
        id: EmojiCategoryId::Objects,
        label: "物品与工具",
        short: "具",
    },
    EmojiCategoryDef {
        id: EmojiCategoryId::Symbols,
        label: "符号与标志",
        short: "符",
    },
];

#[derive(Clone, Debug)]
pub(crate) struct EmojiItem {
    pub(crate) glyph: String,
    pub(crate) name: String,
    pub(crate) search_text: String,
    pub(crate) category: EmojiCategoryId,
    pub(crate) skin_variants: Vec<String>,
}

pub(crate) struct EmojiData {
    pub(crate) items: Vec<EmojiItem>,
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
#[repr(u32)]
pub(crate) enum SymbolGroupId {
    #[default]
    Recent,
    Punctuation,
    Arrows,
    Math,
    Currency,
    Geometric,
    Box,
    Misc,
    Technical,
    Letterlike,
    Numbers,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct SymbolGroupDef {
    pub(crate) id: SymbolGroupId,
    pub(crate) label: &'static str,
    pub(crate) sample: &'static str,
}

pub(crate) const SYMBOL_GROUPS: &[SymbolGroupDef] = &[
    SymbolGroupDef {
        id: SymbolGroupId::Recent,
        label: "最近",
        sample: "近",
    },
    SymbolGroupDef {
        id: SymbolGroupId::Punctuation,
        label: "标点",
        sample: "…",
    },
    SymbolGroupDef {
        id: SymbolGroupId::Arrows,
        label: "箭头",
        sample: "→",
    },
    SymbolGroupDef {
        id: SymbolGroupId::Math,
        label: "数学",
        sample: "∑",
    },
    SymbolGroupDef {
        id: SymbolGroupId::Currency,
        label: "货币",
        sample: "¥",
    },
    SymbolGroupDef {
        id: SymbolGroupId::Geometric,
        label: "几何",
        sample: "◆",
    },
    SymbolGroupDef {
        id: SymbolGroupId::Box,
        label: "制表",
        sample: "┼",
    },
    SymbolGroupDef {
        id: SymbolGroupId::Misc,
        label: "杂项",
        sample: "★",
    },
    SymbolGroupDef {
        id: SymbolGroupId::Technical,
        label: "技术",
        sample: "⌘",
    },
    SymbolGroupDef {
        id: SymbolGroupId::Letterlike,
        label: "字母",
        sample: "™",
    },
    SymbolGroupDef {
        id: SymbolGroupId::Numbers,
        label: "数字",
        sample: "①",
    },
];

#[derive(Clone, Debug)]
pub(crate) struct SymbolItem {
    pub(crate) glyph: String,
    pub(crate) name: String,
    pub(crate) search_text: String,
    pub(crate) category: SymbolGroupId,
}

pub(crate) struct SymbolData {
    pub(crate) items: Vec<SymbolItem>,
}

pub(crate) fn emoji_data() -> &'static EmojiData {
    static DATA: OnceLock<EmojiData> = OnceLock::new();
    DATA.get_or_init(|| {
        let source = gunzip_text(EMOJI_TEST_GZ);
        let annotations = gunzip_text(ANNOTATIONS_ZH_GZ);
        parse_emoji_data(&source, &annotations)
    })
}

pub(crate) fn symbol_data() -> &'static SymbolData {
    static DATA: OnceLock<SymbolData> = OnceLock::new();
    DATA.get_or_init(|| {
        let source = gunzip_text(UNICODE_DATA_GZ);
        parse_unicode_data(&source)
    })
}

pub(crate) fn load_twemoji_svgs() -> Result<HashMap<String, String>, String> {
    let raw = decompress_zstd(TWEMOJI_ZST)?;
    serde_json::from_slice(&raw).map_err(|error| format!("解析 Twemoji JSON 失败：{error}"))
}

pub(crate) fn annotation_key(value: &str) -> String {
    value.chars().filter(|ch| *ch != '\u{fe0f}').collect()
}

fn gunzip_text(packed: &[u8]) -> String {
    let mut decoder = GzDecoder::new(packed);
    let mut out = String::new();
    decoder
        .read_to_string(&mut out)
        .expect("embedded gzip Unicode dataset must decode");
    out
}

fn decompress_zstd(packed: &[u8]) -> Result<Vec<u8>, String> {
    let mut dctx =
        zstd_safe::DCtx::try_create().ok_or_else(|| "创建 Zstd 解码器失败".to_owned())?;
    let mut output = Vec::with_capacity(packed.len().saturating_mul(6));
    let mut scratch = vec![0u8; 64 * 1024];
    let mut pos = 0usize;
    while pos < packed.len() {
        let mut in_buf = zstd_safe::InBuffer::around(&packed[pos..]);
        let mut out_buf = zstd_safe::OutBuffer::around(&mut scratch[..]);
        dctx.decompress_stream(&mut out_buf, &mut in_buf)
            .map_err(|code| format!("Zstd 解压失败 (code {code})"))?;
        pos += in_buf.pos();
        output.extend_from_slice(out_buf.as_slice());
        if in_buf.pos() == 0 && out_buf.pos() == 0 {
            break;
        }
    }
    // Drain any buffered frame tail.
    loop {
        let mut in_buf = zstd_safe::InBuffer::around(&[]);
        let mut out_buf = zstd_safe::OutBuffer::around(&mut scratch[..]);
        let remaining = dctx
            .decompress_stream(&mut out_buf, &mut in_buf)
            .map_err(|code| format!("Zstd 尾部刷新失败 (code {code})"))?;
        if out_buf.pos() > 0 {
            output.extend_from_slice(out_buf.as_slice());
        }
        if remaining == 0 || out_buf.pos() == 0 {
            break;
        }
    }
    Ok(output)
}

#[derive(Default)]
struct Annotation {
    keywords: String,
    name: Option<String>,
}

fn parse_emoji_data(source: &str, annotations_xml: &str) -> EmojiData {
    let annotations = parse_annotations(annotations_xml);
    let mut group = None;
    let mut items = Vec::new();
    let mut item_indices = HashMap::new();
    let mut skin_variants: HashMap<String, Vec<String>> = HashMap::new();

    for line in source.lines() {
        let line = line.trim_end();
        if let Some(value) = line.strip_prefix("# group: ") {
            group = emoji_category_for_group(value);
            continue;
        }
        let Some((code_points, metadata)) = line.split_once(';') else {
            continue;
        };
        if !metadata.trim_start().starts_with("fully-qualified") {
            continue;
        }
        let Some(category) = group else {
            continue;
        };
        let Some(comment) = metadata.split_once('#').map(|(_, value)| value.trim()) else {
            continue;
        };
        let Some(glyph) = code_points_to_string(code_points) else {
            continue;
        };
        let base_glyph = remove_skin_modifiers(&glyph);
        if base_glyph != glyph {
            skin_variants
                .entry(annotation_key(&base_glyph))
                .or_default()
                .push(glyph);
            continue;
        }
        let mut parts = comment.split_whitespace();
        let _ = parts.next();
        let _ = parts.next();
        let english_name = parts.collect::<Vec<_>>().join(" ");
        let key = annotation_key(&glyph);
        let annotation = annotations.get(&key);
        let name = annotation
            .and_then(|a| a.name.clone())
            .unwrap_or_else(|| english_name.clone());
        let keywords = annotation.map(|a| a.keywords.as_str()).unwrap_or("");
        let search_text = format!("{glyph} {name} {english_name} {keywords}").to_lowercase();

        item_indices.insert(key, items.len());
        items.push(EmojiItem {
            glyph,
            name,
            search_text,
            category,
            skin_variants: Vec::new(),
        });
    }

    for (key, variants) in skin_variants {
        if let Some(index) = item_indices.get(&key) {
            items[*index].skin_variants = variants;
        }
    }

    EmojiData { items }
}

fn emoji_category_for_group(group: &str) -> Option<EmojiCategoryId> {
    Some(match group {
        "Smileys & Emotion" => EmojiCategoryId::SmileysEmotion,
        "People & Body" => EmojiCategoryId::PeopleBody,
        "Animals & Nature" => EmojiCategoryId::AnimalsNature,
        "Food & Drink" => EmojiCategoryId::FoodDrink,
        "Travel & Places" => EmojiCategoryId::TravelPlaces,
        "Activities" => EmojiCategoryId::Activities,
        "Objects" => EmojiCategoryId::Objects,
        "Symbols" => EmojiCategoryId::Symbols,
        _ => return None,
    })
}

fn parse_annotations(source: &str) -> HashMap<String, Annotation> {
    let mut annotations: HashMap<String, Annotation> = HashMap::new();
    for line in source.lines() {
        let Some(cp_start) = line.find("<annotation cp=\"") else {
            continue;
        };
        let cp_start = cp_start + "<annotation cp=\"".len();
        let Some(cp_end) = line[cp_start..].find('"') else {
            continue;
        };
        let cp = &line[cp_start..cp_start + cp_end];
        let Some(text_start) = line[cp_start + cp_end..].find('>') else {
            continue;
        };
        let text_start = cp_start + cp_end + text_start + 1;
        let Some(text_end) = line[text_start..].find("</annotation>") else {
            continue;
        };
        let text = unescape_xml(&line[text_start..text_start + text_end]);
        let entry = annotations.entry(annotation_key(cp)).or_default();
        if line.contains("type=\"tts\"") {
            entry.name = Some(text);
        } else {
            entry.keywords = text;
        }
    }
    annotations
}

fn code_points_to_string(code_points: &str) -> Option<String> {
    code_points
        .split_whitespace()
        .map(|cp| u32::from_str_radix(cp, 16).ok().and_then(char::from_u32))
        .collect()
}

fn remove_skin_modifiers(value: &str) -> String {
    value
        .chars()
        .filter(|ch| !matches!(*ch as u32, 0x1F3FB..=0x1F3FF))
        .collect()
}

fn unescape_xml(value: &str) -> String {
    value
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
}

fn parse_unicode_data(source: &str) -> SymbolData {
    let names = parse_character_names(source);
    let mut items = Vec::new();
    let mut seen = HashSet::new();

    for def in SYMBOL_GROUPS {
        if def.id == SymbolGroupId::Recent {
            continue;
        }
        for cp in code_points_for_symbol_group(def.id) {
            let Some(name) = names.get(&cp) else {
                continue;
            };
            if !is_displayable_symbol(cp, name) || !seen.insert(cp) {
                continue;
            }
            let Some(glyph) = char::from_u32(cp).map(|ch| ch.to_string()) else {
                continue;
            };
            let formatted = name.replace('_', " ").to_lowercase();
            let search_text = format!("{glyph} {formatted}");
            items.push(SymbolItem {
                glyph,
                name: formatted,
                search_text,
                category: def.id,
            });
        }
    }

    SymbolData { items }
}

fn parse_character_names(source: &str) -> HashMap<u32, String> {
    let mut names = HashMap::new();
    for line in source.lines() {
        let mut fields = line.split(';');
        let (Some(cp_hex), Some(name), Some(cat)) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let Ok(cp) = u32::from_str_radix(cp_hex, 16) else {
            continue;
        };
        if !name.starts_with('<') && !cat.starts_with('C') {
            names.insert(cp, name.to_owned());
        }
    }
    names
}

fn code_points_for_symbol_group(group: SymbolGroupId) -> Vec<u32> {
    let ranges: &[(u32, u32)] = match group {
        SymbolGroupId::Recent => &[],
        SymbolGroupId::Punctuation => &[(0x3000, 0x303f), (0xff01, 0xff5e)],
        SymbolGroupId::Arrows => &[(0x2190, 0x21ff), (0x27f0, 0x27ff), (0x2900, 0x297f)],
        SymbolGroupId::Math => &[(0x2200, 0x22ff), (0x27c0, 0x27ef), (0x2980, 0x29ff)],
        SymbolGroupId::Currency => &[(0x20a0, 0x20cf)],
        SymbolGroupId::Geometric => &[(0x25a0, 0x25ff)],
        SymbolGroupId::Box => &[(0x2500, 0x257f)],
        SymbolGroupId::Misc => &[(0x2600, 0x26ff), (0x2700, 0x27bf)],
        SymbolGroupId::Technical => &[(0x2300, 0x23ff)],
        SymbolGroupId::Letterlike => &[(0x2100, 0x214f)],
        SymbolGroupId::Numbers => &[(0x2460, 0x24ff)],
    };
    let mut cps = ranges
        .iter()
        .flat_map(|(start, end)| *start..=*end)
        .collect::<Vec<_>>();
    if group == SymbolGroupId::Punctuation {
        cps.extend(
            "!\"#$%&'()*+,-./:;<=>?@[\\]^_`{|}~‘’“”…—–·•©®™°±×÷"
                .chars()
                .map(u32::from),
        );
    }
    cps
}

fn is_displayable_symbol(cp: u32, name: &str) -> bool {
    let Some(ch) = char::from_u32(cp) else {
        return false;
    };
    !ch.is_whitespace()
        && !ch.is_control()
        && !name.starts_with('<')
        && !(0xd800..=0xdfff).contains(&cp)
        && !(0xe000..=0xf8ff).contains(&cp)
}

/// Runtime state for the Materials view owned by `ClipboardPanel`.
pub(crate) struct MaterialsState {
    pub(crate) sub_tab: MaterialsSubTab,
    pub(crate) emoji_category: EmojiCategoryId,
    pub(crate) symbol_group: SymbolGroupId,
    pub(crate) emoji_scroll: ScrollHandle,
    pub(crate) symbol_scroll: ScrollHandle,
    pub(crate) gallery_scroll: ScrollHandle,
    pub(crate) twemoji_svgs: Option<HashMap<String, String>>,
    pub(crate) twemoji_images: HashMap<usize, Arc<RenderImage>>,
    pub(crate) twemoji_failures: HashSet<usize>,
    pub(crate) twemoji_load_task: Option<Task<()>>,
    pub(crate) twemoji_render_task: Option<Task<()>>,
    pub(crate) gallery_service: Option<ImageLibraryService>,
    pub(crate) gallery_groups: Vec<ImageLibraryGroup>,
    pub(crate) active_gallery_group_id: Option<String>,
    pub(crate) gallery_images: Vec<ImageLibraryImage>,
    pub(crate) gallery_error: Option<String>,
    pub(crate) new_group_input: Option<Entity<InputState>>,
    pub(crate) creating_gallery_group: bool,
}

impl Default for MaterialsState {
    fn default() -> Self {
        Self {
            sub_tab: MaterialsSubTab::Emoji,
            emoji_category: EmojiCategoryId::SmileysEmotion,
            symbol_group: SymbolGroupId::Punctuation,
            emoji_scroll: ScrollHandle::new(),
            symbol_scroll: ScrollHandle::new(),
            gallery_scroll: ScrollHandle::new(),
            twemoji_svgs: None,
            twemoji_images: HashMap::new(),
            twemoji_failures: HashSet::new(),
            twemoji_load_task: None,
            twemoji_render_task: None,
            gallery_service: None,
            gallery_groups: Vec::new(),
            active_gallery_group_id: None,
            gallery_images: Vec::new(),
            gallery_error: None,
            new_group_input: None,
            creating_gallery_group: false,
        }
    }
}

impl MaterialsState {
    pub(crate) fn configure_gallery_root(&mut self, root: PathBuf) {
        self.gallery_service = Some(ImageLibraryService::new(root));
        self.reload_gallery();
    }

    pub(crate) fn reload_gallery(&mut self) {
        let Some(service) = self.gallery_service.as_ref() else {
            return;
        };
        match service.load_groups() {
            Ok(mut groups) => {
                if groups.is_empty()
                    && let Ok(default_group) = service.ensure_default_group()
                {
                    groups.push(default_group);
                }
                self.gallery_groups = groups;
                self.gallery_error = None;
                let active_valid = self
                    .active_gallery_group_id
                    .as_ref()
                    .is_some_and(|id| self.gallery_groups.iter().any(|group| &group.id == id));
                if !active_valid {
                    self.active_gallery_group_id =
                        self.gallery_groups.first().map(|group| group.id.clone());
                }
                self.reload_active_gallery_images();
            }
            Err(error) => {
                self.gallery_error = Some(error);
            }
        }
    }

    pub(crate) fn reload_active_gallery_images(&mut self) {
        let Some(service) = self.gallery_service.as_ref() else {
            return;
        };
        let Some(group) = self.active_gallery_group().cloned() else {
            self.gallery_images.clear();
            return;
        };
        match service.list_images(&group) {
            Ok(images) => {
                self.gallery_images = images;
                self.gallery_error = None;
            }
            Err(error) => {
                self.gallery_error = Some(error);
            }
        }
    }

    pub(crate) fn active_gallery_group(&self) -> Option<&ImageLibraryGroup> {
        let id = self.active_gallery_group_id.as_deref()?;
        self.gallery_groups.iter().find(|group| group.id == id)
    }

    pub(crate) fn clear_twemoji_resources(
        &mut self,
        mut window: Option<&mut Window>,
        cx: &mut App,
    ) {
        self.twemoji_load_task = None;
        self.twemoji_render_task = None;
        self.twemoji_svgs = None;
        self.twemoji_failures.clear();
        let images = std::mem::take(&mut self.twemoji_images);
        for image in images.into_values() {
            cx.drop_image(image, window.as_deref_mut());
        }
    }
}

pub(crate) fn ensure_twemoji_loaded<T: 'static>(
    state: &mut MaterialsState,
    extract: fn(&mut T) -> &mut MaterialsState,
    cx: &mut Context<T>,
) {
    if state.twemoji_svgs.is_some() || state.twemoji_load_task.is_some() {
        return;
    }
    let load = cx.background_spawn(async { load_twemoji_svgs() });
    let task = cx.spawn(async move |this, cx| {
        let result = load.await;
        let _ = this.update(cx, |this, cx| {
            let materials = extract(this);
            materials.twemoji_load_task = None;
            if let Ok(svgs) = result {
                materials.twemoji_svgs = Some(svgs);
                cx.notify();
            }
        });
    });
    state.twemoji_load_task = Some(task);
}

pub(crate) fn schedule_twemoji_rasterize<T: 'static>(
    state: &mut MaterialsState,
    indices: Vec<usize>,
    scale: f32,
    extract: fn(&mut T) -> &mut MaterialsState,
    cx: &mut Context<T>,
) {
    if state.twemoji_render_task.is_some() {
        return;
    }
    let Some(svgs) = state.twemoji_svgs.as_ref() else {
        return;
    };
    let data = emoji_data();
    let requests: Vec<(usize, String)> = indices
        .into_iter()
        .filter(|index| {
            !state.twemoji_images.contains_key(index) && !state.twemoji_failures.contains(index)
        })
        .take(48)
        .filter_map(|index| {
            let item = data.items.get(index)?;
            let key = annotation_key(&item.glyph);
            svgs.get(&key).map(|svg| (index, svg.clone()))
        })
        .collect();
    if requests.is_empty() {
        return;
    }
    let renderer = cx.svg_renderer();
    let render_scale = scale.clamp(1.0, 2.0);
    let bg = cx.background_spawn(async move {
        requests
            .into_iter()
            .map(|(index, svg)| {
                let rendered = renderer.render_single_frame(svg.as_bytes(), render_scale);
                (index, rendered.ok())
            })
            .collect::<Vec<_>>()
    });
    let task = cx.spawn(async move |this, cx| {
        let results = bg.await;
        let _ = this.update(cx, |this, cx| {
            let materials = extract(this);
            materials.twemoji_render_task = None;
            let mut changed = false;
            for (index, maybe_img) in results {
                if let Some(image) = maybe_img {
                    materials.twemoji_images.insert(index, image);
                    changed = true;
                } else {
                    materials.twemoji_failures.insert(index);
                }
            }
            if changed {
                cx.notify();
            }
        });
    });
    state.twemoji_render_task = Some(task);
}

#[allow(clippy::type_complexity)]
pub(crate) struct MaterialsCallbacks {
    pub(crate) on_select_sub_tab: Rc<dyn Fn(MaterialsSubTab, &mut Window, &mut App)>,
    pub(crate) on_select_emoji_cat: Rc<dyn Fn(EmojiCategoryId, &mut App)>,
    pub(crate) on_select_symbol_group: Rc<dyn Fn(SymbolGroupId, &mut App)>,
    pub(crate) on_pick_emoji: Rc<dyn Fn(String, &mut Window, &mut App)>,
    pub(crate) on_pick_symbol: Rc<dyn Fn(String, &mut Window, &mut App)>,
    pub(crate) on_select_gallery_group: Rc<dyn Fn(String, &mut App)>,
    pub(crate) on_toggle_new_group: Rc<dyn Fn(bool, &mut Window, &mut App)>,
    pub(crate) on_confirm_new_group: Rc<dyn Fn(&mut Window, &mut App)>,
    pub(crate) on_import_gallery_image: Rc<dyn Fn(&mut Window, &mut App)>,
    pub(crate) on_pick_gallery_image: Rc<dyn Fn(String, String, PathBuf, &mut Window, &mut App)>,
    pub(crate) on_delete_gallery_image: Rc<dyn Fn(PathBuf, &mut App)>,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_materials_view(
    theme: Theme,
    state: &MaterialsState,
    query: &str,
    recent_emojis: &[String],
    recent_symbols: &[String],
    callbacks: MaterialsCallbacks,
) -> (AnyElement, Vec<usize>) {
    let sub_tabs =
        div()
            .flex()
            .items_center()
            .gap_1()
            .mb_1()
            .children(MaterialsSubTab::ALL.into_iter().map(|tab| {
                let selected = state.sub_tab == tab;
                let cb = Rc::clone(&callbacks.on_select_sub_tab);
                Button::new(("materials-sub-tab", tab as usize))
                    .debug_selector(move || format!("materials-sub-tab-{}", tab as usize))
                    .xsmall()
                    .outline()
                    .selected(selected)
                    .label(tab.label())
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        cb(tab, window, cx);
                    })
            }));

    let query_lower = query.trim().to_lowercase();
    let mut visible_emoji_indices = Vec::new();
    let body: AnyElement =
        match state.sub_tab {
            MaterialsSubTab::Emoji => {
                let data = emoji_data();
                let filtered: Vec<usize> = if !query_lower.is_empty() {
                    data.items
                        .iter()
                        .enumerate()
                        .filter(|(_, item)| item.search_text.contains(&query_lower))
                        .map(|(i, _)| i)
                        .take(180)
                        .collect()
                } else if state.emoji_category == EmojiCategoryId::Recent {
                    recent_emojis
                        .iter()
                        .filter_map(|g| data.items.iter().position(|item| item.glyph == *g))
                        .collect()
                } else {
                    data.items
                        .iter()
                        .enumerate()
                        .filter(|(_, item)| item.category == state.emoji_category)
                        .map(|(i, _)| i)
                        .take(180)
                        .collect()
                };
                let vp_bounds = state.emoji_scroll.bounds();
                let cols = ((vp_bounds.size.width.as_f32() + 4.0) / 36.0)
                    .floor()
                    .max(6.0) as usize;
                let scroll_y = (-state.emoji_scroll.offset().y.as_f32()).max(0.0);
                let first_row = (scroll_y / 36.0).floor() as usize;
                let visible_rows = ((vp_bounds.size.height.as_f32() / 36.0).ceil() as usize)
                    .max(8)
                    .saturating_add(4);
                let start = first_row.saturating_sub(1).saturating_mul(cols);
                let window_len = visible_rows.saturating_mul(cols).max(64);
                visible_emoji_indices = filtered
                    .iter()
                    .copied()
                    .skip(start.min(filtered.len()))
                    .take(window_len)
                    .collect();

                let cat_strip = div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .mb_1()
                    .children(EMOJI_CATEGORIES.iter().map(|def| {
                        let active = state.emoji_category == def.id && query_lower.is_empty();
                        let cb = Rc::clone(&callbacks.on_select_emoji_cat);
                        let id = def.id;
                        Button::new(("emoji-cat", id as usize))
                            .xsmall()
                            .ghost()
                            .selected(active)
                            .label(def.short)
                            .tooltip(def.label)
                            .on_click(move |_, _, cx| {
                                cx.stop_propagation();
                                cb(id, cx);
                            })
                    }));

                let grid =
                    if filtered.is_empty() {
                        div()
                            .py_4()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(TEXT_META))
                            .text_color(theme.text_muted)
                            .child(if query_lower.is_empty() {
                                "暂无最近使用的表情"
                            } else {
                                "未找到匹配的表情"
                            })
                            .into_any_element()
                    } else {
                        div()
                            .id("materials-emoji-grid")
                            .debug_selector(|| "materials-emoji-grid".into())
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .track_scroll(&state.emoji_scroll)
                            .child(div().flex().flex_wrap().gap_1().children(
                                filtered.into_iter().map(|idx| {
                                    let item = &data.items[idx];
                                    let glyph = item.glyph.clone();
                                    let tooltip = item.name.clone();
                                    let pick_cb = Rc::clone(&callbacks.on_pick_emoji);
                                    let twemoji = state.twemoji_images.get(&idx).cloned();
                                    div()
                                        .id(("emoji-cell", idx))
                                        .size(px(32.0))
                                        .rounded(px(RADIUS_CONTROL))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(theme.surface_hover))
                                        .tooltip(move |window, cx| {
                                            Tooltip::new(tooltip.clone()).build(window, cx)
                                        })
                                        .on_click(move |_, window, cx| {
                                            cx.stop_propagation();
                                            pick_cb(glyph.clone(), window, cx);
                                        })
                                        .child(if let Some(image) = twemoji {
                                            img(image)
                                                .size(px(22.0))
                                                .object_fit(ObjectFit::Contain)
                                                .into_any_element()
                                        } else {
                                            div()
                                                .text_size(px(TEXT_PAGE_TITLE))
                                                .child(item.glyph.clone())
                                                .into_any_element()
                                        })
                                }),
                            ))
                            .into_any_element()
                    };

                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(cat_strip)
                    .child(grid)
                    .into_any_element()
            }
            MaterialsSubTab::Symbols => {
                let data = symbol_data();
                let filtered: Vec<usize> = if !query_lower.is_empty() {
                    data.items
                        .iter()
                        .enumerate()
                        .filter(|(_, item)| item.search_text.contains(&query_lower))
                        .map(|(i, _)| i)
                        .take(200)
                        .collect()
                } else if state.symbol_group == SymbolGroupId::Recent {
                    recent_symbols
                        .iter()
                        .filter_map(|g| data.items.iter().position(|item| item.glyph == *g))
                        .collect()
                } else {
                    data.items
                        .iter()
                        .enumerate()
                        .filter(|(_, item)| item.category == state.symbol_group)
                        .map(|(i, _)| i)
                        .take(200)
                        .collect()
                };

                let cat_strip = div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .mb_1()
                    .children(SYMBOL_GROUPS.iter().map(|def| {
                        let active = state.symbol_group == def.id && query_lower.is_empty();
                        let cb = Rc::clone(&callbacks.on_select_symbol_group);
                        let id = def.id;
                        Button::new(("symbol-cat", id as usize))
                            .xsmall()
                            .ghost()
                            .selected(active)
                            .label(def.sample)
                            .tooltip(def.label)
                            .on_click(move |_, _, cx| {
                                cx.stop_propagation();
                                cb(id, cx);
                            })
                    }));

                let grid =
                    if filtered.is_empty() {
                        div()
                            .py_4()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(TEXT_META))
                            .text_color(theme.text_muted)
                            .child(if query_lower.is_empty() {
                                "暂无最近使用的符号"
                            } else {
                                "未找到匹配的符号"
                            })
                            .into_any_element()
                    } else {
                        div()
                            .id("materials-symbol-grid")
                            .debug_selector(|| "materials-symbol-grid".into())
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .track_scroll(&state.symbol_scroll)
                            .child(div().flex().flex_wrap().gap_1().children(
                                filtered.into_iter().map(|idx| {
                                    let item = &data.items[idx];
                                    let glyph = item.glyph.clone();
                                    let tooltip = item.name.clone();
                                    let pick_cb = Rc::clone(&callbacks.on_pick_symbol);
                                    div()
                                        .id(("symbol-cell", idx))
                                        .size(px(32.0))
                                        .rounded(px(RADIUS_CONTROL))
                                        .border_1()
                                        .border_color(theme.border_subtle)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(theme.surface_hover))
                                        .tooltip(move |window, cx| {
                                            Tooltip::new(tooltip.clone()).build(window, cx)
                                        })
                                        .on_click(move |_, window, cx| {
                                            cx.stop_propagation();
                                            pick_cb(glyph.clone(), window, cx);
                                        })
                                        .child(
                                            div()
                                                .text_size(px(TEXT_BODY))
                                                .text_color(theme.text)
                                                .child(item.glyph.clone()),
                                        )
                                }),
                            ))
                            .into_any_element()
                    };

                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(cat_strip)
                    .child(grid)
                    .into_any_element()
            }
            MaterialsSubTab::Gallery => {
                let active_group_id = state.active_gallery_group_id.clone().unwrap_or_default();
                let toggle_new_cb = Rc::clone(&callbacks.on_toggle_new_group);
                let import_cb = Rc::clone(&callbacks.on_import_gallery_image);
                let creating = state.creating_gallery_group;

                let mut group_bar = div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .mb_1()
                    .children(state.gallery_groups.iter().enumerate().map(|(i, group)| {
                        let active = group.id == active_group_id;
                        let group_id = group.id.clone();
                        let cb = Rc::clone(&callbacks.on_select_gallery_group);
                        Button::new(("gallery-group-btn", i))
                            .xsmall()
                            .outline()
                            .selected(active)
                            .label(group.name.clone())
                            .on_click(move |_, _, cx| {
                                cx.stop_propagation();
                                cb(group_id.clone(), cx);
                            })
                    }))
                    .child(
                        Button::new("gallery-new-group-btn")
                            .xsmall()
                            .ghost()
                            .icon(MaterialIcon::Add)
                            .tooltip("新建图库分组")
                            .on_click(move |_, window, cx| {
                                cx.stop_propagation();
                                toggle_new_cb(!creating, window, cx);
                            }),
                    )
                    .child(
                        Button::new("gallery-import-image-btn")
                            .xsmall()
                            .outline()
                            .label("导入")
                            .tooltip("导入本地图片到当前分组")
                            .on_click(move |_, window, cx| {
                                cx.stop_propagation();
                                import_cb(window, cx);
                            }),
                    );

                if state.creating_gallery_group
                    && let Some(input_entity) = state.new_group_input.as_ref()
                {
                    let confirm_cb = Rc::clone(&callbacks.on_confirm_new_group);
                    let cancel_cb = Rc::clone(&callbacks.on_toggle_new_group);
                    group_bar = group_bar.child(
                        div()
                            .w_full()
                            .mt_1()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(Input::new(input_entity).xsmall()),
                            )
                            .child(
                                Button::new("gallery-create-group-ok")
                                    .xsmall()
                                    .primary()
                                    .label("创建")
                                    .on_click(move |_, window, cx| {
                                        cx.stop_propagation();
                                        confirm_cb(window, cx);
                                    }),
                            )
                            .child(
                                Button::new("gallery-create-group-cancel")
                                    .xsmall()
                                    .ghost()
                                    .label("取消")
                                    .on_click(move |_, window, cx| {
                                        cx.stop_propagation();
                                        cancel_cb(false, window, cx);
                                    }),
                            ),
                    );
                }

                let filtered_images: Vec<&ImageLibraryImage> = state
                    .gallery_images
                    .iter()
                    .filter(|image| {
                        query_lower.is_empty() || image.name.to_lowercase().contains(&query_lower)
                    })
                    .collect();

                let grid = if filtered_images.is_empty() {
                    div()
                        .py_4()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap_1()
                        .text_size(px(TEXT_META))
                        .text_color(theme.text_muted)
                        .child("当前分组暂无图片，点击「导入」或从剪贴板图片右键「保存到图库」")
                        .into_any_element()
                } else {
                    div()
                        .id("materials-gallery-grid")
                        .debug_selector(|| "materials-gallery-grid".into())
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .track_scroll(&state.gallery_scroll)
                        .child(div().flex().flex_wrap().gap_2().children(
                            filtered_images.into_iter().enumerate().map(|(i, image)| {
                                let path = image.path.clone();
                                let del_path = image.path.clone();
                                let file_name = image.file_name.clone();
                                let group_id = active_group_id.clone();
                                let title = image.name.clone();
                                let pick_cb = Rc::clone(&callbacks.on_pick_gallery_image);
                                let del_cb = Rc::clone(&callbacks.on_delete_gallery_image);
                                div()
                                    .id(("gallery-tile", i))
                                    .group(format!("gallery-tile-{i}"))
                                    .relative()
                                    .w(px(76.0))
                                    .h(px(76.0))
                                    .rounded(px(RADIUS_CONTROL))
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .bg(theme.surface)
                                    .overflow_hidden()
                                    .cursor_pointer()
                                    .hover(move |s| s.border_color(theme.accent))
                                    .tooltip(move |window, cx| {
                                        Tooltip::new(title.clone()).build(window, cx)
                                    })
                                    .on_click(move |_, window, cx| {
                                        cx.stop_propagation();
                                        pick_cb(
                                            group_id.clone(),
                                            file_name.clone(),
                                            path.clone(),
                                            window,
                                            cx,
                                        );
                                    })
                                    .child(
                                        img(image.path.clone())
                                            .size_full()
                                            .object_fit(ObjectFit::Contain),
                                    )
                                    .when(image.is_gif, |tile| {
                                        tile.child(
                                            div()
                                                .absolute()
                                                .left_1()
                                                .top_1()
                                                .px_1()
                                                .rounded(px(RADIUS_CONTROL))
                                                .bg(theme.surface_raised)
                                                .text_size(px(TEXT_META))
                                                .text_color(theme.text)
                                                .child("GIF"),
                                        )
                                    })
                                    .child(
                                        div()
                                            .absolute()
                                            .top_1()
                                            .right_1()
                                            .invisible()
                                            .group_hover(format!("gallery-tile-{i}"), |s| {
                                                s.visible()
                                            })
                                            .child(
                                                Button::new(("gallery-del", i))
                                                    .xsmall()
                                                    .ghost()
                                                    .icon(MaterialIcon::Close)
                                                    .tooltip("从图库删除")
                                                    .on_click(move |_, _, cx| {
                                                        cx.stop_propagation();
                                                        del_cb(del_path.clone(), cx);
                                                    }),
                                            ),
                                    )
                            }),
                        ))
                        .into_any_element()
                };

                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(group_bar)
                    .when_some(state.gallery_error.as_ref(), |col, err| {
                        col.child(
                            div()
                                .h(px(CONTROL_HEIGHT_COMPACT))
                                .text_size(px(TEXT_LABEL))
                                .text_color(theme.danger)
                                .child(err.clone()),
                        )
                    })
                    .child(grid)
                    .into_any_element()
            }
        };

    (
        div()
            .debug_selector(|| "clipboard-materials-surface".into())
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(sub_tabs)
            .child(body)
            .into_any_element(),
        visible_emoji_indices,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_complete_unicode_emoji_and_symbol_catalogs_and_twemoji_bundle() {
        let emojis = emoji_data();
        assert!(emojis.items.len() > 1_500);
        assert!(
            emojis
                .items
                .iter()
                .any(|item| item.glyph == "😀" && item.category == EmojiCategoryId::SmileysEmotion)
        );
        assert!(emojis.items.iter().any(|item| item.glyph == "👨‍👩‍👧‍👦"));
        assert!(
            emojis
                .items
                .iter()
                .any(|item| item.glyph == "👋" && item.skin_variants.len() == 5)
        );
        assert!(!emojis.items.iter().any(|item| item.glyph == "👋🏻"));

        let symbols = symbol_data();
        assert!(symbols.items.len() > 500);
        assert!(
            symbols
                .items
                .iter()
                .any(|item| item.glyph == "→" && item.category == SymbolGroupId::Arrows)
        );
        assert!(symbols.items.iter().any(|item| item.glyph == "∑"));
        assert!(symbols.items.iter().any(|item| item.glyph == "€"));

        let svgs = load_twemoji_svgs().expect("unpack embedded twemoji.json.zst");
        assert!(svgs.len() > 1_500);
        assert!(svgs.contains_key(&annotation_key("😀")));
        assert!(svgs.contains_key(&annotation_key("👨‍👩‍👧‍👦")));
    }
}
