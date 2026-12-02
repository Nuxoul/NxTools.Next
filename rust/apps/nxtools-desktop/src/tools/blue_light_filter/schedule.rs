//! Pure wall-clock schedule evaluation and smooth transition ramp math
//! for the blue-light filter.

use chrono::{Local, Timelike as _};
use jiff::civil::Time as CivilTime;
use nxtools_core::{
    BLUE_LIGHT_MAX_KELVIN, BLUE_LIGHT_MIN_KELVIN, BlueLightFilterMode, BlueLightFilterSettings,
};

const MINUTES_PER_DAY_F32: f32 = 1440.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SchedulePhase {
    Manual,
    Day,
    TransitioningToNight,
    Night,
    TransitioningToDay,
}

impl SchedulePhase {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Manual => "手动模式",
            Self::Day => "白天时段",
            Self::TransitioningToNight => "正在过渡至夜间",
            Self::Night => "夜间时段",
            Self::TransitioningToDay => "正在过渡至白天",
        }
    }

    pub(crate) fn is_transitioning(self) -> bool {
        matches!(self, Self::TransitioningToNight | Self::TransitioningToDay)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ScheduleSnapshot {
    pub(crate) target_kelvin: u16,
    pub(crate) phase: SchedulePhase,
}

pub(crate) fn local_minutes_of_day() -> f32 {
    let now = Local::now().time();
    now.hour() as f32 * 60.0 + now.minute() as f32 + now.second() as f32 / 60.0
}

pub(crate) fn minutes_to_naive_time(minutes: u16) -> CivilTime {
    let clamped = minutes % 1440;
    CivilTime::new((clamped / 60) as i8, (clamped % 60) as i8, 0, 0).unwrap_or(CivilTime::MIN)
}

pub(crate) fn naive_time_to_minutes(time: CivilTime) -> u16 {
    let hour = u16::from(time.hour().max(0) as u8);
    let minute = u16::from(time.minute().max(0) as u8);
    (hour * 60 + minute).min(1439)
}

/// Evaluates the target color temperature at `now_minutes` (`0.0..1440.0`) on the local day circle.
///
/// Handles both same-day windows (e.g. `18:00–23:00`) and midnight-crossing windows
/// (e.g. `22:00–07:00`). Transition ramps begin at `night_start` (day -> night) and
/// `night_end` (night -> day) and are clamped so consecutive ramps never overlap.
pub(crate) fn evaluate_schedule(
    settings: &BlueLightFilterSettings,
    now_minutes: f32,
) -> ScheduleSnapshot {
    if settings.mode == BlueLightFilterMode::Manual {
        return ScheduleSnapshot {
            target_kelvin: settings
                .manual_kelvin
                .clamp(BLUE_LIGHT_MIN_KELVIN, BLUE_LIGHT_MAX_KELVIN),
            phase: SchedulePhase::Manual,
        };
    }

    let day_k = settings
        .day_kelvin
        .clamp(BLUE_LIGHT_MIN_KELVIN, BLUE_LIGHT_MAX_KELVIN);
    let night_k = settings
        .night_kelvin
        .clamp(BLUE_LIGHT_MIN_KELVIN, BLUE_LIGHT_MAX_KELVIN);

    let start = f32::from(settings.night_start_minutes % 1440);
    let end = f32::from(settings.night_end_minutes % 1440);
    let night_len = (end - start).rem_euclid(MINUTES_PER_DAY_F32);
    if night_len <= f32::EPSILON || (MINUTES_PER_DAY_F32 - night_len) <= f32::EPSILON {
        return ScheduleSnapshot {
            target_kelvin: night_k,
            phase: SchedulePhase::Night,
        };
    }
    let day_len = MINUTES_PER_DAY_F32 - night_len;

    let transition = f32::from(settings.transition_minutes);
    let fade_in = transition.min(night_len);
    let fade_out = transition.min(day_len);

    let now = now_minutes.rem_euclid(MINUTES_PER_DAY_F32);
    let since_night_start = (now - start).rem_euclid(MINUTES_PER_DAY_F32);

    if since_night_start < night_len {
        if fade_in > 0.0 && since_night_start < fade_in {
            let progress = (since_night_start / fade_in).clamp(0.0, 1.0);
            return ScheduleSnapshot {
                target_kelvin: lerp_kelvin(day_k, night_k, progress),
                phase: SchedulePhase::TransitioningToNight,
            };
        }
        return ScheduleSnapshot {
            target_kelvin: night_k,
            phase: SchedulePhase::Night,
        };
    }

    let since_day_start = since_night_start - night_len;
    if fade_out > 0.0 && since_day_start < fade_out {
        let progress = (since_day_start / fade_out).clamp(0.0, 1.0);
        return ScheduleSnapshot {
            target_kelvin: lerp_kelvin(night_k, day_k, progress),
            phase: SchedulePhase::TransitioningToDay,
        };
    }

    ScheduleSnapshot {
        target_kelvin: day_k,
        phase: SchedulePhase::Day,
    }
}

fn lerp_kelvin(from: u16, to: u16, progress: f32) -> u16 {
    let value = f32::from(from) + (f32::from(to) - f32::from(from)) * progress;
    (value.round() as u16).clamp(BLUE_LIGHT_MIN_KELVIN, BLUE_LIGHT_MAX_KELVIN)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scheduled(
        start_h: u16,
        start_m: u16,
        end_h: u16,
        end_m: u16,
        transition: u16,
    ) -> BlueLightFilterSettings {
        BlueLightFilterSettings {
            enabled: true,
            mode: BlueLightFilterMode::Scheduled,
            day_kelvin: 6500,
            night_kelvin: 3500,
            night_start_minutes: start_h * 60 + start_m,
            night_end_minutes: end_h * 60 + end_m,
            transition_minutes: transition,
            ..Default::default()
        }
    }

    #[test]
    fn manual_mode_always_returns_manual_kelvin() {
        let settings = BlueLightFilterSettings {
            mode: BlueLightFilterMode::Manual,
            manual_kelvin: 4100,
            ..Default::default()
        };
        let snap = evaluate_schedule(&settings, 23.0 * 60.0);
        assert_eq!(snap.target_kelvin, 4100);
        assert_eq!(snap.phase, SchedulePhase::Manual);
    }

    #[test]
    fn midnight_crossing_schedule_evaluates_day_ramps_and_night() {
        let settings = scheduled(22, 0, 7, 0, 30);

        // Noon -> steady day.
        assert_eq!(
            evaluate_schedule(&settings, 12.0 * 60.0),
            ScheduleSnapshot {
                target_kelvin: 6500,
                phase: SchedulePhase::Day,
            }
        );

        // 22:15 -> halfway through 30-min fade-in (6500 -> 3500 = 5000 K).
        assert_eq!(
            evaluate_schedule(&settings, 22.0 * 60.0 + 15.0),
            ScheduleSnapshot {
                target_kelvin: 5000,
                phase: SchedulePhase::TransitioningToNight,
            }
        );

        // 01:00 -> after midnight, steady night.
        assert_eq!(
            evaluate_schedule(&settings, 60.0),
            ScheduleSnapshot {
                target_kelvin: 3500,
                phase: SchedulePhase::Night,
            }
        );

        // 07:15 -> halfway through 30-min fade-out (3500 -> 6500 = 5000 K).
        assert_eq!(
            evaluate_schedule(&settings, 7.0 * 60.0 + 15.0),
            ScheduleSnapshot {
                target_kelvin: 5000,
                phase: SchedulePhase::TransitioningToDay,
            }
        );

        // 07:30 -> back to steady day.
        assert_eq!(
            evaluate_schedule(&settings, 7.0 * 60.0 + 30.0),
            ScheduleSnapshot {
                target_kelvin: 6500,
                phase: SchedulePhase::Day,
            }
        );
    }

    #[test]
    fn same_day_schedule_and_zero_transition_switch_immediately() {
        let settings = scheduled(18, 0, 23, 0, 0);
        assert_eq!(
            evaluate_schedule(&settings, 17.0 * 60.0 + 59.0).phase,
            SchedulePhase::Day
        );
        assert_eq!(
            evaluate_schedule(&settings, 18.0 * 60.0),
            ScheduleSnapshot {
                target_kelvin: 3500,
                phase: SchedulePhase::Night,
            }
        );
        assert_eq!(
            evaluate_schedule(&settings, 23.0 * 60.0),
            ScheduleSnapshot {
                target_kelvin: 6500,
                phase: SchedulePhase::Day,
            }
        );
    }

    #[test]
    fn naive_time_conversion_roundtrips() {
        let t = minutes_to_naive_time(22 * 60 + 35);
        assert_eq!(naive_time_to_minutes(t), 22 * 60 + 35);
    }
}
