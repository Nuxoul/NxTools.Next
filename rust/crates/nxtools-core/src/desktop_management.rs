//! Durable basket metadata only. Directories remain independent, ordinary user content.

use std::{
    collections::{BTreeMap, HashSet},
    path::PathBuf,
};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DesktopEdge {
    Left,
    #[default]
    Right,
    Top,
    Bottom,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DesktopTileSize {
    Small,
    #[default]
    Medium,
    Large,
}

fn is_default_tile_size(size: &DesktopTileSize) -> bool {
    *size == DesktopTileSize::Medium
}

fn default_true() -> bool {
    true
}

fn is_true(value: &bool) -> bool {
    *value
}

fn default_panel_opacity() -> u8 {
    94
}

fn is_default_panel_opacity(value: &u8) -> bool {
    *value == default_panel_opacity()
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct DesktopBasketLayout {
    pub columns: u8,
    pub rows: u8,
    #[serde(default, skip_serializing_if = "is_default_tile_size")]
    pub tile_size: DesktopTileSize,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub auto_grid: bool,
}

impl Default for DesktopBasketLayout {
    fn default() -> Self {
        Self {
            columns: 3,
            rows: 2,
            tile_size: DesktopTileSize::Medium,
            auto_grid: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DesktopBasket {
    pub id: Uuid,
    pub name: String,
    /// Absolute external directory; metadata edits never create, move or delete it.
    pub directory: PathBuf,
    /// Persistent Windows display device name, not an HMONITOR or enumeration index.
    pub display_device_name: String,
    #[serde(default)]
    pub edge: DesktopEdge,
    /// Along-edge fraction, independent of display origin, work-area dimensions and DPI.
    pub anchor: f64,
    #[serde(default = "default_panel_width")]
    pub panel_width: f32,
    #[serde(default = "default_panel_height")]
    pub panel_height: f32,
    #[serde(default)]
    pub layout: DesktopBasketLayout,
    /// Ordered direct-child names, not resolved shortcut targets or a content database.
    #[serde(default)]
    pub order: Vec<String>,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub auto_collapse_on_outside_click: bool,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub auto_collapse_on_open: bool,
    #[serde(
        default = "default_panel_opacity",
        skip_serializing_if = "is_default_panel_opacity"
    )]
    pub panel_opacity: u8,
    /// Original parent directory per direct-child item name, used to restore items on removal.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub item_origins: BTreeMap<String, PathBuf>,
}

fn default_panel_width() -> f32 {
    360.0
}

fn default_panel_height() -> f32 {
    320.0
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct DesktopManagementSettings {
    pub enabled: bool,
    pub baskets: Vec<DesktopBasket>,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub auto_sync_desktop_shortcuts: bool,
}

impl Default for DesktopManagementSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            baskets: Vec::new(),
            auto_sync_desktop_shortcuts: true,
        }
    }
}

impl DesktopManagementSettings {
    /// Trim display names only. Never discard records, change bindings or access storage.
    pub fn normalize(&mut self) {
        for basket in &mut self.baskets {
            basket.name = basket.name.trim().to_owned();
        }
    }

    /// Invalid records are errors, including when disabled; no filesystem access is needed.
    pub fn validate(&self) -> Result<(), String> {
        let mut ids = HashSet::new();
        for basket in &self.baskets {
            if !ids.insert(basket.id) {
                return Err(format!("duplicate desktop basket ID {}", basket.id));
            }
            if basket.name.trim().is_empty() {
                return Err(format!(
                    "desktop basket {} requires a nonempty name",
                    basket.id
                ));
            }
            if !basket.directory.is_absolute() {
                return Err(format!(
                    "desktop basket {} requires an absolute directory",
                    basket.id
                ));
            }
            if !basket.anchor.is_finite() || !(0.0..=1.0).contains(&basket.anchor) {
                return Err(format!(
                    "desktop basket {} anchor must be finite and between 0 and 1",
                    basket.id
                ));
            }
            if !basket.panel_width.is_finite()
                || basket.panel_width <= 0.0
                || !basket.panel_height.is_finite()
                || basket.panel_height <= 0.0
            {
                return Err(format!(
                    "desktop basket {} panel dimensions must be positive and finite",
                    basket.id
                ));
            }
            if !(1..=8).contains(&basket.layout.columns) || !(1..=8).contains(&basket.layout.rows) {
                return Err(format!(
                    "desktop basket {} layout columns and rows must be between 1 and 8",
                    basket.id
                ));
            }
            if !(50..=100).contains(&basket.panel_opacity) {
                return Err(format!(
                    "desktop basket {} panel_opacity must be between 50 and 100",
                    basket.id
                ));
            }
            if basket.order.iter().any(|name| {
                name.is_empty()
                    || matches!(name.as_str(), "." | "..")
                    || name.contains(['/', '\\', ':', '\0'])
            }) {
                return Err(format!(
                    "desktop basket {} order requires direct-child names",
                    basket.id
                ));
            }
            for (name, origin) in &basket.item_origins {
                if name.is_empty()
                    || matches!(name.as_str(), "." | "..")
                    || name.contains(['/', '\\', ':', '\0'])
                    || !origin.is_absolute()
                {
                    return Err(format!(
                        "desktop basket {} item_origins requires direct-child names and absolute paths",
                        basket.id
                    ));
                }
            }
        }
        Ok(())
    }

    /// The caller holds the original config lock and has validated all three snapshots.
    /// Latest basket sequence is retained; new IDs append in desired order. Item order is one leaf.
    pub(crate) fn merge_changes(&mut self, baseline: &Self, desired: &Self) -> Result<(), String> {
        self.baskets.retain(|latest| {
            !baseline.baskets.iter().any(|old| old.id == latest.id)
                || desired.baskets.iter().any(|new| new.id == latest.id)
        });
        for edited in &desired.baskets {
            let old = baseline.baskets.iter().find(|old| old.id == edited.id);
            let latest = self
                .baskets
                .iter_mut()
                .find(|latest| latest.id == edited.id);
            match (old, latest) {
                (Some(old), Some(latest)) => latest.merge_changes(old, edited),
                (Some(old), None) if old != edited => {
                    return Err(format!(
                        "desktop basket {} was concurrently removed; reload before editing",
                        edited.id
                    ));
                }
                (Some(_), None) => {}
                (None, Some(latest)) if latest != edited => {
                    return Err(format!(
                        "desktop basket {} already exists with different metadata; reload before adding",
                        edited.id
                    ));
                }
                (None, Some(_)) => {}
                (None, None) => self.baskets.push(edited.clone()),
            }
        }
        if desired.enabled != baseline.enabled {
            self.enabled = desired.enabled;
        }
        if desired.auto_sync_desktop_shortcuts != baseline.auto_sync_desktop_shortcuts {
            self.auto_sync_desktop_shortcuts = desired.auto_sync_desktop_shortcuts;
        }
        Ok(())
    }
}

impl DesktopBasket {
    fn merge_changes(&mut self, baseline: &Self, desired: &Self) {
        macro_rules! merge {
            ($field:ident) => {
                if desired.$field != baseline.$field {
                    self.$field.clone_from(&desired.$field);
                }
            };
        }
        merge!(name);
        merge!(directory);
        merge!(display_device_name);
        merge!(edge);
        merge!(anchor);
        merge!(panel_width);
        merge!(panel_height);
        merge!(layout);
        merge!(order);
        merge!(auto_collapse_on_outside_click);
        merge!(auto_collapse_on_open);
        merge!(panel_opacity);
        merge!(item_origins);
    }
}
