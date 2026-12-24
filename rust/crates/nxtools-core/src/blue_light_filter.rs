//! Durable configuration, validation, and blackbody color-temperature math
//! for the standalone blue-light filter under Other Tools.

use serde::{Deserialize, Serialize};

pub const MIN_KELVIN: u16 = 2000;
pub const MAX_KELVIN: u16 = 6500;
pub const STEP_KELVIN: u16 = 100;

pub const DEFAULT_MANUAL_KELVIN: u16 = 3600;
pub const DEFAULT_DAY_KELVIN: u16 = 6500;
pub const DEFAULT_NIGHT_KELVIN: u16 = 3600;

pub const MINUTES_PER_DAY: u16 = 24 * 60;
pub const DEFAULT_NIGHT_START_MINUTES: u16 = 22 * 60;
pub const DEFAULT_NIGHT_END_MINUTES: u16 = 7 * 60;

pub const ALLOWED_TRANSITION_MINUTES: [u16; 4] = [0, 15, 30, 60];
pub const DEFAULT_TRANSITION_MINUTES: u16 = 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColorTemperaturePreset {
    pub label: &'static str,
    pub kelvin: u16,
}

pub const COLOR_TEMPERATURE_PRESETS: [ColorTemperaturePreset; 4] = [
    ColorTemperaturePreset {
        label: "睡前暖光",
        kelvin: 2700,
    },
    ColorTemperaturePreset {
        label: "夜间护眼",
        kelvin: 3600,
    },
    ColorTemperaturePreset {
        label: "柔和办公",
        kelvin: 4500,
    },
    ColorTemperaturePreset {
        label: "标准日光",
        kelvin: 6500,
    },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlueLightFilterMode {
    #[default]
    Manual,
    Scheduled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BlueLightFilterSettings {
    pub enabled: bool,
    pub mode: BlueLightFilterMode,
    pub manual_kelvin: u16,
    pub day_kelvin: u16,
    pub night_kelvin: u16,
    pub night_start_minutes: u16,
    pub night_end_minutes: u16,
    pub transition_minutes: u16,
    pub suppress_in_fullscreen: bool,
}

impl Default for BlueLightFilterSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            mode: BlueLightFilterMode::Manual,
            manual_kelvin: DEFAULT_MANUAL_KELVIN,
            day_kelvin: DEFAULT_DAY_KELVIN,
            night_kelvin: DEFAULT_NIGHT_KELVIN,
            night_start_minutes: DEFAULT_NIGHT_START_MINUTES,
            night_end_minutes: DEFAULT_NIGHT_END_MINUTES,
            transition_minutes: DEFAULT_TRANSITION_MINUTES,
            suppress_in_fullscreen: true,
        }
    }
}

impl BlueLightFilterSettings {
    pub fn normalize(&mut self) {
        self.manual_kelvin = snap_in_range_kelvin(self.manual_kelvin);
        self.day_kelvin = snap_in_range_kelvin(self.day_kelvin);
        self.night_kelvin = snap_in_range_kelvin(self.night_kelvin);
    }

    pub fn validate(&self) -> Result<(), String> {
        for (label, kelvin) in [
            ("手动色温", self.manual_kelvin),
            ("白天色温", self.day_kelvin),
            ("夜间色温", self.night_kelvin),
        ] {
            if !(MIN_KELVIN..=MAX_KELVIN).contains(&kelvin) {
                return Err(format!(
                    "{label}必须在 {MIN_KELVIN} K 到 {MAX_KELVIN} K 之间"
                ));
            }
        }
        if self.night_start_minutes >= MINUTES_PER_DAY || self.night_end_minutes >= MINUTES_PER_DAY
        {
            return Err("定时时间必须在 00:00 到 23:59 之间".into());
        }
        if self.mode == BlueLightFilterMode::Scheduled
            && self.night_start_minutes == self.night_end_minutes
        {
            return Err("夜间开始与结束时间不能相同".into());
        }
        if !ALLOWED_TRANSITION_MINUTES.contains(&self.transition_minutes) {
            return Err("过渡时长仅支持 0、15、30 或 60 分钟".into());
        }
        Ok(())
    }
}

fn snap_in_range_kelvin(kelvin: u16) -> u16 {
    if !(MIN_KELVIN..=MAX_KELVIN).contains(&kelvin) {
        return kelvin;
    }
    let offset = kelvin - MIN_KELVIN;
    let snapped = ((offset + STEP_KELVIN / 2) / STEP_KELVIN) * STEP_KELVIN;
    (MIN_KELVIN + snapped).min(MAX_KELVIN)
}

/// Converts a Kelvin color temperature in `2000..=6500` into normalized RGB
/// multipliers `(r, g, b)` where `6500 K` maps exactly to `[1.0, 1.0, 1.0]`.
///
/// Mirrors `ColorTemperatureMath.ComputeRgbMultipliers` in C# PlatformHost.
pub fn kelvin_to_rgb_multipliers(kelvin: u16) -> [f32; 3] {
    let clamped = kelvin.clamp(MIN_KELVIN, MAX_KELVIN);
    if clamped == MAX_KELVIN {
        return [1.0, 1.0, 1.0];
    }
    let (_, g_ref, b_ref) = raw_tanner_helland(MAX_KELVIN as f64);
    let (r, g, b) = raw_tanner_helland(clamped as f64);
    [
        r as f32,
        (g / g_ref).clamp(0.0, 1.0) as f32,
        (b / b_ref).clamp(0.0, 1.0) as f32,
    ]
}

fn raw_tanner_helland(kelvin: f64) -> (f64, f64, f64) {
    let t = kelvin / 100.0;
    let r = 1.0;
    let g = ((99.470_802_586_1 * t.ln() - 161.119_568_166_1) / 255.0).clamp(0.0, 1.0);
    let b = if t <= 19.0 {
        0.0
    } else {
        ((138.517_731_223_1 * (t - 10.0).ln() - 305.044_792_730_7) / 255.0).clamp(0.0, 1.0)
    };
    (r, g, b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AppConfig;

    #[test]
    fn defaults_are_disabled_and_valid() {
        let settings = BlueLightFilterSettings::default();
        assert!(!settings.enabled);
        assert_eq!(settings.mode, BlueLightFilterMode::Manual);
        assert_eq!(settings.manual_kelvin, 3600);
        assert_eq!(settings.day_kelvin, 6500);
        assert_eq!(settings.night_kelvin, 3600);
        assert_eq!(settings.night_start_minutes, 22 * 60);
        assert_eq!(settings.night_end_minutes, 7 * 60);
        assert_eq!(settings.transition_minutes, 30);
        assert!(settings.suppress_in_fullscreen);
        assert!(settings.validate().is_ok());
    }

    #[test]
    fn validation_rejects_out_of_range_values_and_equal_schedule_bounds() {
        let too_warm = BlueLightFilterSettings {
            manual_kelvin: 1800,
            ..Default::default()
        };
        assert!(too_warm.validate().is_err());

        let too_cool = BlueLightFilterSettings {
            day_kelvin: 7000,
            ..Default::default()
        };
        assert!(too_cool.validate().is_err());

        let bad_time = BlueLightFilterSettings {
            night_start_minutes: 1440,
            ..Default::default()
        };
        assert!(bad_time.validate().is_err());

        let mut equal_scheduled = BlueLightFilterSettings {
            mode: BlueLightFilterMode::Scheduled,
            night_start_minutes: 22 * 60,
            night_end_minutes: 22 * 60,
            ..Default::default()
        };
        assert!(equal_scheduled.validate().is_err());
        // Manual mode tolerates equal schedule bounds until switched to Scheduled.
        equal_scheduled.mode = BlueLightFilterMode::Manual;
        assert!(equal_scheduled.validate().is_ok());

        let bad_transition = BlueLightFilterSettings {
            transition_minutes: 20,
            ..Default::default()
        };
        assert!(bad_transition.validate().is_err());
    }

    #[test]
    fn normalize_snaps_valid_kelvin_to_step_without_masking_out_of_range() {
        let mut settings = BlueLightFilterSettings {
            manual_kelvin: 3640,
            night_kelvin: 2760,
            day_kelvin: 7200,
            ..Default::default()
        };
        settings.normalize();
        assert_eq!(settings.manual_kelvin, 3600);
        assert_eq!(settings.night_kelvin, 2800);
        assert_eq!(settings.day_kelvin, 7200);
        assert!(settings.validate().is_err());
    }

    #[test]
    fn kelvin_curve_is_identity_at_6500k_and_warmer_at_lower_kelvin() {
        assert_eq!(kelvin_to_rgb_multipliers(6500), [1.0, 1.0, 1.0]);
        let warm_3600 = kelvin_to_rgb_multipliers(3600);
        let warm_2000 = kelvin_to_rgb_multipliers(2000);
        assert_eq!(warm_3600[0], 1.0);
        assert!(warm_3600[1] > warm_2000[1] && warm_3600[1] < 1.0);
        assert!(warm_3600[2] > warm_2000[2] && warm_3600[2] < warm_3600[1]);
        assert!(warm_2000[2] > 0.0 && warm_2000[2] < 0.25);
    }

    #[test]
    fn section_update_preserves_unrelated_config_fields() {
        let dir = std::env::temp_dir().join(format!(
            "nxtools-blue-light-config-test-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("config.json");

        let mut initial = AppConfig::default();
        initial.markdown_reader.enabled = true;
        initial.save_to(&path).expect("seed config");

        let updated = AppConfig::update_blue_light_filter_settings(
            &path,
            BlueLightFilterSettings {
                enabled: true,
                mode: BlueLightFilterMode::Scheduled,
                night_kelvin: 2900,
                ..Default::default()
            },
        )
        .expect("update blue light section");

        assert!(updated.blue_light_filter.enabled);
        assert_eq!(
            updated.blue_light_filter.mode,
            BlueLightFilterMode::Scheduled
        );
        assert_eq!(updated.blue_light_filter.night_kelvin, 2900);
        assert!(updated.markdown_reader.enabled);

        let reloaded = AppConfig::load_from(&path).expect("reload config");
        assert_eq!(reloaded.blue_light_filter, updated.blue_light_filter);
        assert!(reloaded.markdown_reader.enabled);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
