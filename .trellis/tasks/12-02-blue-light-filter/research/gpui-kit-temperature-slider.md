# GPUI Kit v0.10.0 Official Color Temperature Slider Recipe

Source: `https://raw.githubusercontent.com/longbridge/gpui-kit/v0.10.0/crates/story/src/stories/slider_story.rs`
User-provided visual reference: `Color temperature — Place a color scale beside a regular slider.`

## Exact Official Pattern

1. **State (`gpui_kit::component::slider::SliderState`)**:
   - Uses `SliderState::new().min(...).max(...).step(100.).default_value(...)` (story example: `min(2000.).max(6500.).step(100.).default_value(3600.)`).
   - Emits `SliderEvent::Change(SliderValue)` during drag/key-step and `SliderEvent::Release(SliderValue)` on release/commit.
2. **Theme-derived scale colors (no hardcoded palette fork)**:
   ```rust
   let neutral_temperature = if cx.theme().mode.is_dark() {
       cx.theme().foreground
   } else {
       cx.theme().background
   };
   let warm_temperature = neutral_temperature.blend(cx.theme().warning.opacity(0.85));
   let cool_temperature = neutral_temperature.blend(cx.theme().info.opacity(0.65));
   let temperature_radius = cx.theme().radius_full();
   ```
3. **Layout structure**:
   - Vertical stack (`v_flex().gap_3()`):
     - Header row (`h_flex().items_center().justify_between()`): title on the left, `{kelvin:.0} K` in `text_sm().text_color(cx.theme().muted_foreground)` on the right.
     - Color scale bar (`h_flex().w_full().h_3()`): two `flex_1().h_full()` segments forming a pill (`temperature_radius` on outer corners, `px(0.)` on the seam):
       - Left half: `linear_gradient(90., linear_color_stop(warm_temperature, 0.), linear_color_stop(neutral_temperature, 1.))`
       - Right half: `linear_gradient(90., linear_color_stop(neutral_temperature, 0.), linear_color_stop(cool_temperature, 1.))`
     - Regular official `Slider::new(&state).disabled(...)` placed directly below the color scale (NOT overlaid on top of the gradient bar and NOT a hand-painted slider).

## Local Compatibility Check

Verified against locked `vendor/gpui-component-0100/src/slider.rs` and `vendor/gpui-base-0100/src/slider.rs`:
- `gpui_kit::component::slider::{Slider, SliderEvent, SliderScale, SliderState, SliderValue}` are all publicly exported.
- `gpui_kit::{Corners, linear_color_stop, linear_gradient, px}` and `ActiveTheme` (`cx.theme().warning`, `info`, `foreground`, `background`, `muted_foreground`, `radius_full()`, `mode.is_dark()`) are all available in locked Kit 0.10.0.
