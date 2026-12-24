//! Official GPUI Kit 0.12.0 settings view for Selection Dot (`滑动小点`).

use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::form::{Field, Form};
use gpui_kit::component::group_box::{GroupBox, GroupBoxVariants as _};
use gpui_kit::component::input::{
    Input, InputEvent, InputState, NumberInput, NumberInputEvent, StepAction,
};
use gpui_kit::component::label::Label;
use gpui_kit::component::list::ListItem;
use gpui_kit::component::select::{Select, SelectEvent, SelectItem, SelectState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{
    Disableable as _, IndexPath, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render,
    SharedString, Styled as _, Subscription, Window, div, prelude::FluentBuilder as _, px,
};
use nxtools_core::{
    ClipboardHotKey, ClipboardHotKeyModifier, CustomQuickActionEntry,
    SELECTION_DOT_MAX_AUTO_HIDE_SECONDS, SELECTION_DOT_MAX_SIZE_PX,
    SELECTION_DOT_MIN_AUTO_HIDE_SECONDS, SELECTION_DOT_MIN_SIZE_PX, SearchEngineEntry,
    SelectionDotBrowserMode, SelectionDotButtonStyle, SelectionDotClickAction,
    SelectionDotDirection, SelectionDotProcessFilterMode, SelectionDotSettings,
    SelectionDotTranslateEngine, SelectionDotTranslateTarget, SelectionDotTriggerModifier,
    default_selection_dot_custom_actions, default_selection_dot_search_engines,
};

use super::application::SelectionDotApplication;
use crate::theme::Theme;
use crate::ui::components::tooltip::description_help;
use crate::ui::metrics::{FEATURE_WINDOW_TITLE_LANE_HEIGHT, ordinary_rem};

#[derive(Clone, Copy)]
struct DirectionChoice(SelectionDotDirection);

impl DirectionChoice {
    const ALL: [Self; 4] = [
        Self(SelectionDotDirection::AutoHorizontal),
        Self(SelectionDotDirection::AutoVertical),
        Self(SelectionDotDirection::HorizontalOnly),
        Self(SelectionDotDirection::VerticalOnly),
    ];

    fn label(self) -> &'static str {
        match self.0 {
            SelectionDotDirection::AutoHorizontal => "自动（横向优先）",
            SelectionDotDirection::AutoVertical => "自动（竖向优先）",
            SelectionDotDirection::HorizontalOnly => "固定横向（左/右）",
            SelectionDotDirection::VerticalOnly => "固定竖向（上/下）",
        }
    }
}

impl SelectItem for DirectionChoice {
    type Value = SelectionDotDirection;
    fn title(&self) -> SharedString {
        self.label().into()
    }
    fn value(&self) -> &Self::Value {
        &self.0
    }
}

#[derive(Clone, Copy)]
struct ButtonStyleChoice(SelectionDotButtonStyle);

impl ButtonStyleChoice {
    const ALL: [Self; 2] = [
        Self(SelectionDotButtonStyle::IconAndLabel),
        Self(SelectionDotButtonStyle::IconOnly),
    ];

    fn label(self) -> &'static str {
        match self.0 {
            SelectionDotButtonStyle::IconAndLabel => "图标 + 简短文字",
            SelectionDotButtonStyle::IconOnly => "仅图标",
        }
    }
}

impl SelectItem for ButtonStyleChoice {
    type Value = SelectionDotButtonStyle;
    fn title(&self) -> SharedString {
        self.label().into()
    }
    fn value(&self) -> &Self::Value {
        &self.0
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BrowserModeKind {
    SystemDefault,
    Custom,
}

#[derive(Clone, Copy)]
struct BrowserModeChoice(BrowserModeKind);

impl BrowserModeChoice {
    const ALL: [Self; 2] = [
        Self(BrowserModeKind::SystemDefault),
        Self(BrowserModeKind::Custom),
    ];

    fn label(self) -> &'static str {
        match self.0 {
            BrowserModeKind::SystemDefault => "系统默认浏览器",
            BrowserModeKind::Custom => "自定义浏览器程序",
        }
    }
}

impl SelectItem for BrowserModeChoice {
    type Value = BrowserModeKind;
    fn title(&self) -> SharedString {
        self.label().into()
    }
    fn value(&self) -> &Self::Value {
        &self.0
    }
}

#[derive(Clone, Copy)]
struct TriggerModifierChoice(SelectionDotTriggerModifier);

impl TriggerModifierChoice {
    const ALL: [Self; 4] = [
        Self(SelectionDotTriggerModifier::None),
        Self(SelectionDotTriggerModifier::Alt),
        Self(SelectionDotTriggerModifier::Ctrl),
        Self(SelectionDotTriggerModifier::Shift),
    ];

    fn label(self) -> &'static str {
        match self.0 {
            SelectionDotTriggerModifier::None => "无需按键（直接划词）",
            SelectionDotTriggerModifier::Alt => "按住 Alt 划词",
            SelectionDotTriggerModifier::Ctrl => "按住 Ctrl 划词",
            SelectionDotTriggerModifier::Shift => "按住 Shift 划词",
        }
    }
}

impl SelectItem for TriggerModifierChoice {
    type Value = SelectionDotTriggerModifier;
    fn title(&self) -> SharedString {
        self.label().into()
    }
    fn value(&self) -> &Self::Value {
        &self.0
    }
}

#[derive(Clone, Copy)]
struct DotClickActionChoice(SelectionDotClickAction);

impl DotClickActionChoice {
    const ALL: [Self; 5] = [
        Self(SelectionDotClickAction::Expand),
        Self(SelectionDotClickAction::SmartOpenOrExpand),
        Self(SelectionDotClickAction::Search),
        Self(SelectionDotClickAction::Translate),
        Self(SelectionDotClickAction::Copy),
    ];

    fn label(self) -> &'static str {
        match self.0 {
            SelectionDotClickAction::Expand => "展开工具栏（默认）",
            SelectionDotClickAction::SmartOpenOrExpand => "优先智能打开，否则展开",
            SelectionDotClickAction::Search => "立即浏览器搜索",
            SelectionDotClickAction::Translate => "立即划词翻译",
            SelectionDotClickAction::Copy => "立即复制文本",
        }
    }
}

impl SelectItem for DotClickActionChoice {
    type Value = SelectionDotClickAction;
    fn title(&self) -> SharedString {
        self.label().into()
    }
    fn value(&self) -> &Self::Value {
        &self.0
    }
}

#[derive(Clone, Copy)]
struct ProcessFilterModeChoice(SelectionDotProcessFilterMode);

impl ProcessFilterModeChoice {
    const ALL: [Self; 2] = [
        Self(SelectionDotProcessFilterMode::Blacklist),
        Self(SelectionDotProcessFilterMode::Whitelist),
    ];

    fn label(self) -> &'static str {
        match self.0 {
            SelectionDotProcessFilterMode::Blacklist => "黑名单（排除列表内应用）",
            SelectionDotProcessFilterMode::Whitelist => "白名单（仅列表内应用生效）",
        }
    }
}

impl SelectItem for ProcessFilterModeChoice {
    type Value = SelectionDotProcessFilterMode;
    fn title(&self) -> SharedString {
        self.label().into()
    }
    fn value(&self) -> &Self::Value {
        &self.0
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SummonHotkeyPreset {
    Disabled,
    AltQ,
    AltD,
    AltS,
    CtrlAltS,
    CtrlShiftD,
}

impl SummonHotkeyPreset {
    const ALL: [Self; 6] = [
        Self::Disabled,
        Self::AltQ,
        Self::AltD,
        Self::AltS,
        Self::CtrlAltS,
        Self::CtrlShiftD,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Disabled => "未启用",
            Self::AltQ => "Alt+Q",
            Self::AltD => "Alt+D",
            Self::AltS => "Alt+S",
            Self::CtrlAltS => "Ctrl+Alt+S",
            Self::CtrlShiftD => "Ctrl+Shift+D",
        }
    }

    fn to_hotkey(self) -> Option<ClipboardHotKey> {
        match self {
            Self::Disabled => None,
            Self::AltQ => Some(ClipboardHotKey::new(
                vec![ClipboardHotKeyModifier::Alt],
                "Q",
                "Alt+Q",
            )),
            Self::AltD => Some(ClipboardHotKey::new(
                vec![ClipboardHotKeyModifier::Alt],
                "D",
                "Alt+D",
            )),
            Self::AltS => Some(ClipboardHotKey::new(
                vec![ClipboardHotKeyModifier::Alt],
                "S",
                "Alt+S",
            )),
            Self::CtrlAltS => Some(ClipboardHotKey::new(
                vec![
                    ClipboardHotKeyModifier::Control,
                    ClipboardHotKeyModifier::Alt,
                ],
                "S",
                "Ctrl+Alt+S",
            )),
            Self::CtrlShiftD => Some(ClipboardHotKey::new(
                vec![
                    ClipboardHotKeyModifier::Control,
                    ClipboardHotKeyModifier::Shift,
                ],
                "D",
                "Ctrl+Shift+D",
            )),
        }
    }

    fn from_hotkey(hk: Option<&ClipboardHotKey>) -> Self {
        let Some(hk) = hk else {
            return Self::Disabled;
        };
        for preset in Self::ALL {
            if preset.to_hotkey().as_ref() == Some(hk) {
                return preset;
            }
        }
        Self::Disabled
    }
}

#[derive(Clone, Copy)]
struct SummonHotkeyChoice(SummonHotkeyPreset);

impl SelectItem for SummonHotkeyChoice {
    type Value = SummonHotkeyPreset;
    fn title(&self) -> SharedString {
        self.0.label().into()
    }
    fn value(&self) -> &Self::Value {
        &self.0
    }
}

#[derive(Clone, Copy)]
struct TranslateEngineChoice(SelectionDotTranslateEngine);

impl TranslateEngineChoice {
    const ALL: [Self; 4] = [
        Self(SelectionDotTranslateEngine::Auto),
        Self(SelectionDotTranslateEngine::Edge),
        Self(SelectionDotTranslateEngine::Google),
        Self(SelectionDotTranslateEngine::MyMemory),
    ];

    fn label(self) -> &'static str {
        match self.0 {
            SelectionDotTranslateEngine::Auto => "自动主备（Edge → Google → MyMemory）",
            SelectionDotTranslateEngine::Edge => "Microsoft Edge（免 Key 直连）",
            SelectionDotTranslateEngine::Google => "Google Translate（免 Key）",
            SelectionDotTranslateEngine::MyMemory => "MyMemory 公共接口（免 Key）",
        }
    }
}

impl SelectItem for TranslateEngineChoice {
    type Value = SelectionDotTranslateEngine;
    fn title(&self) -> SharedString {
        self.label().into()
    }
    fn value(&self) -> &Self::Value {
        &self.0
    }
}

#[derive(Clone, Copy)]
struct TranslateTargetChoice(SelectionDotTranslateTarget);

impl TranslateTargetChoice {
    const ALL: [Self; 5] = [
        Self(SelectionDotTranslateTarget::AutoZhEn),
        Self(SelectionDotTranslateTarget::ZhHans),
        Self(SelectionDotTranslateTarget::En),
        Self(SelectionDotTranslateTarget::Ja),
        Self(SelectionDotTranslateTarget::Ko),
    ];

    fn label(self) -> &'static str {
        match self.0 {
            SelectionDotTranslateTarget::AutoZhEn => "自动（中 ↔ 英互译）",
            SelectionDotTranslateTarget::ZhHans => "简体中文",
            SelectionDotTranslateTarget::En => "English",
            SelectionDotTranslateTarget::Ja => "日本語",
            SelectionDotTranslateTarget::Ko => "한국어",
        }
    }
}

impl SelectItem for TranslateTargetChoice {
    type Value = SelectionDotTranslateTarget;
    fn title(&self) -> SharedString {
        self.label().into()
    }
    fn value(&self) -> &Self::Value {
        &self.0
    }
}

pub(crate) struct SelectionDotSettingsView {
    owner: Entity<SelectionDotApplication>,
    active_tab: usize,
    dwell_input: Entity<InputState>,
    dot_size_input: Entity<InputState>,
    direction_select: Entity<SelectState<Vec<DirectionChoice>>>,
    button_style_select: Entity<SelectState<Vec<ButtonStyleChoice>>>,
    trigger_modifier_select: Entity<SelectState<Vec<TriggerModifierChoice>>>,
    dot_click_action_select: Entity<SelectState<Vec<DotClickActionChoice>>>,
    summon_hotkey_select: Entity<SelectState<Vec<SummonHotkeyChoice>>>,
    process_filter_mode_select: Entity<SelectState<Vec<ProcessFilterModeChoice>>>,
    translate_engine_select: Entity<SelectState<Vec<TranslateEngineChoice>>>,
    translate_target_select: Entity<SelectState<Vec<TranslateTargetChoice>>>,
    browser_mode_select: Entity<SelectState<Vec<BrowserModeChoice>>>,
    browser_path_input: Entity<InputState>,
    blacklist_input: Entity<InputState>,
    new_custom_name_input: Entity<InputState>,
    new_custom_url_input: Entity<InputState>,
    new_engine_name_input: Entity<InputState>,
    new_engine_url_input: Entity<InputState>,
    local_error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl SelectionDotSettingsView {
    pub(crate) fn new(
        owner: Entity<SelectionDotApplication>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial = owner.read(cx).settings().clone();

        let dwell_input = cx.new(|cx| {
            let mut state = InputState::new(window, cx);
            state.set_value(initial.dot_auto_hide_seconds.to_string(), window, cx);
            state
        });
        let dot_size_input = cx.new(|cx| {
            let mut state = InputState::new(window, cx);
            state.set_value(initial.dot_size_px.to_string(), window, cx);
            state
        });

        let dir_choices = DirectionChoice::ALL.to_vec();
        let dir_idx = dir_choices
            .iter()
            .position(|c| c.0 == initial.direction)
            .map(|r| IndexPath::default().row(r));
        let direction_select = cx.new(|cx| SelectState::new(dir_choices, dir_idx, window, cx));

        let style_choices = ButtonStyleChoice::ALL.to_vec();
        let style_idx = style_choices
            .iter()
            .position(|c| c.0 == initial.button_style)
            .map(|r| IndexPath::default().row(r));
        let button_style_select =
            cx.new(|cx| SelectState::new(style_choices, style_idx, window, cx));

        let mod_choices = TriggerModifierChoice::ALL.to_vec();
        let mod_idx = mod_choices
            .iter()
            .position(|c| c.0 == initial.trigger_modifier)
            .map(|r| IndexPath::default().row(r));
        let trigger_modifier_select =
            cx.new(|cx| SelectState::new(mod_choices, mod_idx, window, cx));

        let click_choices = DotClickActionChoice::ALL.to_vec();
        let click_idx = click_choices
            .iter()
            .position(|c| c.0 == initial.dot_click_action)
            .map(|r| IndexPath::default().row(r));
        let dot_click_action_select =
            cx.new(|cx| SelectState::new(click_choices, click_idx, window, cx));

        let hk_choices: Vec<SummonHotkeyChoice> = SummonHotkeyPreset::ALL
            .into_iter()
            .map(SummonHotkeyChoice)
            .collect();
        let current_hk = SummonHotkeyPreset::from_hotkey(initial.summon_hotkey.as_ref());
        let hk_idx = hk_choices
            .iter()
            .position(|c| c.0 == current_hk)
            .map(|r| IndexPath::default().row(r));
        let summon_hotkey_select = cx.new(|cx| SelectState::new(hk_choices, hk_idx, window, cx));

        let filter_choices = ProcessFilterModeChoice::ALL.to_vec();
        let filter_idx = filter_choices
            .iter()
            .position(|c| c.0 == initial.process_filter_mode)
            .map(|r| IndexPath::default().row(r));
        let process_filter_mode_select =
            cx.new(|cx| SelectState::new(filter_choices, filter_idx, window, cx));

        let tr_engine_choices = TranslateEngineChoice::ALL.to_vec();
        let tr_engine_idx = tr_engine_choices
            .iter()
            .position(|c| c.0 == initial.translate_engine)
            .map(|r| IndexPath::default().row(r));
        let translate_engine_select =
            cx.new(|cx| SelectState::new(tr_engine_choices, tr_engine_idx, window, cx));

        let tr_target_choices = TranslateTargetChoice::ALL.to_vec();
        let tr_target_idx = tr_target_choices
            .iter()
            .position(|c| c.0 == initial.translate_target)
            .map(|r| IndexPath::default().row(r));
        let translate_target_select =
            cx.new(|cx| SelectState::new(tr_target_choices, tr_target_idx, window, cx));

        let (browser_kind, initial_browser_path) = match &initial.browser_mode {
            SelectionDotBrowserMode::SystemDefault => {
                (BrowserModeKind::SystemDefault, String::new())
            }
            SelectionDotBrowserMode::CustomExecutable { path } => {
                (BrowserModeKind::Custom, path.clone())
            }
        };
        let browser_choices = BrowserModeChoice::ALL.to_vec();
        let browser_idx = browser_choices
            .iter()
            .position(|c| c.0 == browser_kind)
            .map(|r| IndexPath::default().row(r));
        let browser_mode_select =
            cx.new(|cx| SelectState::new(browser_choices, browser_idx, window, cx));

        let browser_path_input = cx.new(|cx| {
            let mut state = InputState::new(window, cx)
                .placeholder(r"例如 C:\Program Files\Google\Chrome\Application\chrome.exe");
            state.set_value(initial_browser_path, window, cx);
            state
        });
        let blacklist_input = cx
            .new(|cx| InputState::new(window, cx).placeholder("输入进程名，如 code.exe 或 wechat"));
        let new_custom_name_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("按钮名称，如 DeepL"));
        let new_custom_url_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("网址模板（含 %s），如 https://www.deepl.com/translator#auto/zh/%s")
        });
        let new_engine_name_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("引擎名称，如 豆瓣"));
        let new_engine_url_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("网址模板（含 %s），如 https://www.douban.com/search?q=%s")
        });

        let mut subscriptions = Vec::new();
        subscriptions.push(cx.subscribe_in(
            &dwell_input,
            window,
            |this, input, event: &NumberInputEvent, window, cx| {
                let NumberInputEvent::Step(step) = *event;
                let current = this.owner.read(cx).settings().dot_auto_hide_seconds;
                let next_val = match step {
                    StepAction::Increment => current
                        .saturating_add(1)
                        .min(SELECTION_DOT_MAX_AUTO_HIDE_SECONDS),
                    StepAction::Decrement => current
                        .saturating_sub(1)
                        .max(SELECTION_DOT_MIN_AUTO_HIDE_SECONDS),
                };
                input.update(cx, |s, cx| s.set_value(next_val.to_string(), window, cx));
                this.mutate_settings(cx, move |s| s.dot_auto_hide_seconds = next_val);
            },
        ));

        subscriptions.push(cx.subscribe_in(
            &dwell_input,
            window,
            |this, input, event: &InputEvent, window, cx| {
                if !matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    return;
                }
                let raw = input.read(cx).value().trim().to_owned();
                let current = this.owner.read(cx).settings().dot_auto_hide_seconds;
                let next_val = raw
                    .parse::<u8>()
                    .map(|v| {
                        v.clamp(
                            SELECTION_DOT_MIN_AUTO_HIDE_SECONDS,
                            SELECTION_DOT_MAX_AUTO_HIDE_SECONDS,
                        )
                    })
                    .unwrap_or(current);
                input.update(cx, |s, cx| s.set_value(next_val.to_string(), window, cx));
                if next_val != current {
                    this.mutate_settings(cx, move |s| s.dot_auto_hide_seconds = next_val);
                }
            },
        ));

        subscriptions.push(cx.subscribe_in(
            &dot_size_input,
            window,
            |this, input, event: &NumberInputEvent, window, cx| {
                let NumberInputEvent::Step(step) = *event;
                let current = this.owner.read(cx).settings().dot_size_px;
                let next_val = match step {
                    StepAction::Increment => {
                        current.saturating_add(2).min(SELECTION_DOT_MAX_SIZE_PX)
                    }
                    StepAction::Decrement => {
                        current.saturating_sub(2).max(SELECTION_DOT_MIN_SIZE_PX)
                    }
                };
                input.update(cx, |s, cx| s.set_value(next_val.to_string(), window, cx));
                this.mutate_settings(cx, move |s| s.dot_size_px = next_val);
            },
        ));

        subscriptions.push(cx.subscribe_in(
            &dot_size_input,
            window,
            |this, input, event: &InputEvent, window, cx| {
                if !matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    return;
                }
                let raw = input.read(cx).value().trim().to_owned();
                let current = this.owner.read(cx).settings().dot_size_px;
                let next_val = raw
                    .parse::<u8>()
                    .map(|v| v.clamp(SELECTION_DOT_MIN_SIZE_PX, SELECTION_DOT_MAX_SIZE_PX))
                    .unwrap_or(current);
                input.update(cx, |s, cx| s.set_value(next_val.to_string(), window, cx));
                if next_val != current {
                    this.mutate_settings(cx, move |s| s.dot_size_px = next_val);
                }
            },
        ));

        subscriptions.push(cx.subscribe(
            &direction_select,
            |this, _, event: &SelectEvent<Vec<DirectionChoice>>, cx| {
                let SelectEvent::Confirm(Some(direction)) = *event else {
                    return;
                };
                this.mutate_settings(cx, move |s| s.direction = direction);
            },
        ));

        subscriptions.push(cx.subscribe(
            &button_style_select,
            |this, _, event: &SelectEvent<Vec<ButtonStyleChoice>>, cx| {
                let SelectEvent::Confirm(Some(style)) = *event else {
                    return;
                };
                this.mutate_settings(cx, move |s| s.button_style = style);
            },
        ));

        subscriptions.push(cx.subscribe(
            &trigger_modifier_select,
            |this, _, event: &SelectEvent<Vec<TriggerModifierChoice>>, cx| {
                let SelectEvent::Confirm(Some(modifier)) = *event else {
                    return;
                };
                this.mutate_settings(cx, move |s| s.trigger_modifier = modifier);
            },
        ));

        subscriptions.push(cx.subscribe(
            &dot_click_action_select,
            |this, _, event: &SelectEvent<Vec<DotClickActionChoice>>, cx| {
                let SelectEvent::Confirm(Some(action)) = *event else {
                    return;
                };
                this.mutate_settings(cx, move |s| s.dot_click_action = action);
            },
        ));

        subscriptions.push(cx.subscribe(
            &summon_hotkey_select,
            |this, _, event: &SelectEvent<Vec<SummonHotkeyChoice>>, cx| {
                let SelectEvent::Confirm(Some(preset)) = *event else {
                    return;
                };
                let hotkey = preset.to_hotkey();
                this.mutate_settings(cx, move |s| s.summon_hotkey = hotkey);
            },
        ));

        subscriptions.push(cx.subscribe(
            &process_filter_mode_select,
            |this, _, event: &SelectEvent<Vec<ProcessFilterModeChoice>>, cx| {
                let SelectEvent::Confirm(Some(mode)) = *event else {
                    return;
                };
                this.mutate_settings(cx, move |s| s.process_filter_mode = mode);
            },
        ));

        subscriptions.push(cx.subscribe(
            &translate_engine_select,
            |this, _, event: &SelectEvent<Vec<TranslateEngineChoice>>, cx| {
                let SelectEvent::Confirm(Some(engine)) = *event else {
                    return;
                };
                this.mutate_settings(cx, move |s| s.translate_engine = engine);
            },
        ));

        subscriptions.push(cx.subscribe(
            &translate_target_select,
            |this, _, event: &SelectEvent<Vec<TranslateTargetChoice>>, cx| {
                let SelectEvent::Confirm(Some(target)) = *event else {
                    return;
                };
                this.mutate_settings(cx, move |s| s.translate_target = target);
            },
        ));

        subscriptions.push(cx.subscribe(
            &browser_mode_select,
            |this, _, event: &SelectEvent<Vec<BrowserModeChoice>>, cx| {
                let SelectEvent::Confirm(Some(kind)) = *event else {
                    return;
                };
                match kind {
                    BrowserModeKind::SystemDefault => {
                        this.local_error = None;
                        this.mutate_settings(cx, |s| {
                            s.browser_mode = SelectionDotBrowserMode::SystemDefault;
                        });
                    }
                    BrowserModeKind::Custom => {
                        let path = this.browser_path_input.read(cx).value().trim().to_owned();
                        if path.is_empty() {
                            this.local_error = Some(
                                "请输入自定义浏览器的 .exe 绝对路径并点击「应用路径」。".into(),
                            );
                            cx.notify();
                        } else {
                            this.local_error = None;
                            this.mutate_settings(cx, move |s| {
                                s.browser_mode = SelectionDotBrowserMode::CustomExecutable { path };
                            });
                        }
                    }
                }
            },
        ));

        subscriptions.push(cx.observe_in(&owner, window, |this, owner, window, cx| {
            let picked = owner.update(cx, |app, _| app.take_last_picked_process());
            if picked.is_some() {
                this.local_error = None;
            }
            let dwell = owner.read(cx).settings().dot_auto_hide_seconds.to_string();
            let dot_size = owner.read(cx).settings().dot_size_px.to_string();
            let dwell_input = this.dwell_input.clone();
            let dot_size_input = this.dot_size_input.clone();
            cx.defer_in(window, move |this, window, cx| {
                if dwell_input.read(cx).value() != dwell {
                    dwell_input.update(cx, |s, cx| s.set_value(dwell, window, cx));
                }
                if dot_size_input.read(cx).value() != dot_size {
                    dot_size_input.update(cx, |s, cx| s.set_value(dot_size, window, cx));
                }
                this.local_error = None;
                cx.notify();
            });
        }));

        Self {
            owner,
            active_tab: 0,
            dwell_input,
            dot_size_input,
            direction_select,
            button_style_select,
            trigger_modifier_select,
            dot_click_action_select,
            summon_hotkey_select,
            process_filter_mode_select,
            translate_engine_select,
            translate_target_select,
            browser_mode_select,
            browser_path_input,
            blacklist_input,
            new_custom_name_input,
            new_custom_url_input,
            new_engine_name_input,
            new_engine_url_input,
            local_error: None,
            _subscriptions: subscriptions,
        }
    }

    fn mutate_settings(
        &self,
        cx: &mut Context<Self>,
        mutate: impl FnOnce(&mut SelectionDotSettings) + 'static,
    ) {
        let owner = self.owner.downgrade();
        cx.defer(move |cx| {
            if let Some(owner) = owner.upgrade() {
                owner.update(cx, |app, cx| {
                    let mut next = app.settings().clone();
                    mutate(&mut next);
                    app.update_settings(next, cx);
                });
            }
        });
    }

    fn render_general_tab(
        &mut self,
        settings: &SelectionDotSettings,
        paused_remaining_minutes: Option<u32>,
        picking: bool,
        theme: Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let drag_enabled = settings.trigger_on_drag;
        let dbl_enabled = settings.trigger_on_double_click;
        let fallback_enabled = settings.clipboard_fallback_enabled;
        let fullscreen_enabled = settings.suppress_in_fullscreen;
        let is_whitelist = settings.process_filter_mode == SelectionDotProcessFilterMode::Whitelist;

        let pause_controls = if let Some(mins) = paused_remaining_minutes {
            h_flex()
                .items_center()
                .gap_2()
                .child(
                    Tag::warning()
                        .small()
                        .child(format!("已暂停（约剩 {mins} 分钟）")),
                )
                .child(
                    Button::new("sd-pause-resume")
                        .xsmall()
                        .outline()
                        .label("立即恢复")
                        .on_click(cx.listener(|this, _, _, cx| {
                            let owner = this.owner.downgrade();
                            cx.defer(move |cx| {
                                if let Some(owner) = owner.upgrade() {
                                    owner.update(cx, |app, cx| app.resume_from_pause(cx));
                                }
                            });
                        })),
                )
                .into_any_element()
        } else {
            h_flex()
                .items_center()
                .gap_1()
                .child(
                    Button::new("sd-pause-30m")
                        .xsmall()
                        .outline()
                        .label("暂停 30 分钟")
                        .disabled(!settings.enabled)
                        .on_click(cx.listener(|this, _, _, cx| {
                            let owner = this.owner.downgrade();
                            cx.defer(move |cx| {
                                if let Some(owner) = owner.upgrade() {
                                    owner.update(cx, |app, cx| app.pause_for_minutes(30, cx));
                                }
                            });
                        })),
                )
                .child(
                    Button::new("sd-pause-60m")
                        .xsmall()
                        .outline()
                        .label("暂停 1 小时")
                        .disabled(!settings.enabled)
                        .on_click(cx.listener(|this, _, _, cx| {
                            let owner = this.owner.downgrade();
                            cx.defer(move |cx| {
                                if let Some(owner) = owner.upgrade() {
                                    owner.update(cx, |app, cx| app.pause_for_minutes(60, cx));
                                }
                            });
                        })),
                )
                .into_any_element()
        };

        let form = Form::horizontal()
            .small()
            .label_width(px(210.0))
            .child(setting_field(
                "sd-temp-pause-help",
                "临时免打扰暂停",
                "画图、写长文档或批量框选时一键暂停，到期自动恢复（重启后不保留暂停状态）。",
                pause_controls,
            ))
            .child(setting_field(
                "sd-drag-help",
                "拖拽划词触发",
                "按住左键滑动选中文本松开后弹出小点。",
                Switch::new("sd-trigger-drag")
                    .checked(drag_enabled)
                    .accessibility_label("拖拽划词触发")
                    .on_change(cx.listener(|this, requested: &bool, _, cx| {
                        let requested = *requested;
                        this.mutate_settings(cx, move |s| s.trigger_on_drag = requested);
                    })),
            ))
            .child(setting_field(
                "sd-dbl-help",
                "双/三击选词触发",
                "双击选词或三击选段后同样弹出小点。",
                Switch::new("sd-trigger-double-click")
                    .checked(dbl_enabled)
                    .accessibility_label("双/三击选词触发")
                    .on_change(cx.listener(|this, requested: &bool, _, cx| {
                        let requested = *requested;
                        this.mutate_settings(cx, move |s| s.trigger_on_double_click = requested);
                    })),
            ))
            .child(setting_field(
                "sd-trigger-mod-help",
                "防误触修饰键",
                "设为按住 Alt/Ctrl/Shift 时，仅在按住该键划词才弹出小点，彻底避免日常框选误触。",
                Select::new(&self.trigger_modifier_select).accessibility_label("防误触修饰键"),
            ))
            .child(setting_field(
                "sd-dot-click-help",
                "点击小圆点直达动作",
                "鼠标悬停小圆点仍展开完整工具栏；直接左键点击小圆点可执行所选快捷动作。",
                Select::new(&self.dot_click_action_select).accessibility_label("点击小圆点直达动作"),
            ))
            .child(setting_field(
                "sd-summon-hk-help",
                "键盘选词呼出快捷键",
                "使用 Shift+方向键 或 Ctrl+A 选词后，按此全局快捷键直接呼出小点/工具栏。",
                Select::new(&self.summon_hotkey_select).accessibility_label("键盘选词呼出快捷键"),
            ))
            .child(setting_field(
                "sd-fallback-help",
                "安全剪贴板兜底取词",
                "仅当目标软件不支持 UIA 时暂停捕获并模拟 Ctrl+C 后还原原剪贴板；所有终端进程永久禁用此兜底。",
                Switch::new("sd-clipboard-fallback")
                    .checked(fallback_enabled)
                    .accessibility_label("安全剪贴板兜底取词")
                    .on_change(cx.listener(|this, requested: &bool, _, cx| {
                        let requested = *requested;
                        this.mutate_settings(cx, move |s| s.clipboard_fallback_enabled = requested);
                    })),
            ))
            .child(setting_field(
                "sd-fullscreen-help",
                "全屏应用自动避让",
                "独占全屏或无边框全屏游戏/视频播放时不弹出小点。",
                Switch::new("sd-suppress-fullscreen")
                    .checked(fullscreen_enabled)
                    .accessibility_label("全屏应用自动避让")
                    .on_change(cx.listener(|this, requested: &bool, _, cx| {
                        let requested = *requested;
                        this.mutate_settings(cx, move |s| s.suppress_in_fullscreen = requested);
                    })),
            ))
            .child(setting_field(
                "sd-dwell-help",
                "小点停留时长",
                "2–120 秒内未移入小点则自动隐藏（默认 64 秒）。",
                NumberInput::new(&self.dwell_input).suffix("秒"),
            ))
            .child(setting_field(
                "sd-dot-size-help",
                "小圆点大小",
                "自定义划词后悬浮小圆点的尺寸（16–36 px），修改后下次划词立即生效。",
                {
                    let current_size = settings.dot_size_px;
                    let presets: &[(&str, &str, u8)] = &[
                        ("sd-dot-size-sm", "小", 18),
                        ("sd-dot-size-md", "中", 22),
                        ("sd-dot-size-lg", "大", 28),
                    ];
                    let mut row = h_flex().items_center().gap_2().child(
                        div()
                            .w(px(116.0))
                            .child(NumberInput::new(&self.dot_size_input).suffix("px")),
                    );
                    for &(id, label, value) in presets {
                        let btn = Button::new(id)
                            .xsmall()
                            .label(label)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let input = this.dot_size_input.clone();
                                input.update(cx, |s, cx| {
                                    s.set_value(value.to_string(), window, cx)
                                });
                                this.mutate_settings(cx, move |s| s.dot_size_px = value);
                            }));
                        let btn = if current_size == value {
                            btn.primary()
                        } else {
                            btn.outline()
                        };
                        row = row.child(btn);
                    }
                    row
                },
            ))
            .child(setting_field(
                "sd-direction-help",
                "展开方向偏好",
                "优先按所选轴向展开，屏幕边缘空间不足时自动反向翻转或跨轴兜底。",
                Select::new(&self.direction_select).accessibility_label("展开方向偏好"),
            ))
            .child(setting_field(
                "sd-style-help",
                "工具栏按钮样式",
                "默认展示图标 + 简短文字；可切换为更紧凑的仅图标模式。",
                Select::new(&self.button_style_select).accessibility_label("工具栏按钮样式"),
            ));

        // Process filter group (Blacklist / Whitelist)
        let source_hwnd = crate::ui::native_window_handle(window).unwrap_or_default();
        let mut blacklist_items = v_flex().gap_1().w_full();
        if settings.excluded_processes.is_empty() {
            let empty_hint = if is_whitelist {
                "当前为白名单模式且列表为空（不会在任何应用弹出）；请添加或拾取允许的应用。"
            } else {
                "暂无排除应用；可手动输入进程名或点击「拾取窗口」添加。"
            };
            blacklist_items = blacklist_items.child(
                Label::new(empty_hint)
                    .text_xs()
                    .text_color(theme.text_muted),
            );
        } else {
            for (idx, proc_name) in settings.excluded_processes.iter().enumerate() {
                let proc_remove = proc_name.clone();
                blacklist_items = blacklist_items.child(
                    ListItem::new(("sd-blacklist-item", idx)).h(px(28.0)).child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .child(Label::new(proc_name.clone()).text_xs())
                            .child(
                                Button::new(("sd-blacklist-remove", idx))
                                    .xsmall()
                                    .ghost()
                                    .label("移除")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let owner = this.owner.downgrade();
                                        let proc_remove = proc_remove.clone();
                                        cx.defer(move |cx| {
                                            if let Some(owner) = owner.upgrade() {
                                                owner.update(cx, |app, cx| {
                                                    app.remove_excluded_process(&proc_remove, cx);
                                                });
                                            }
                                        });
                                    })),
                            ),
                    ),
                );
            }
        }

        let filter_title = if is_whitelist {
            "应用过滤规则（当前：白名单模式）"
        } else {
            "应用过滤规则（当前：黑名单模式）"
        };
        let blacklist_box = GroupBox::new().outline().title(filter_title).child(
            v_flex()
                .gap_2()
                .w_full()
                .child(
                    Select::new(&self.process_filter_mode_select)
                        .accessibility_label("应用过滤模式"),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .w_full()
                        .child(div().flex_1().child(Input::new(&self.blacklist_input)))
                        .child(
                            Button::new("sd-blacklist-add")
                                .small()
                                .outline()
                                .label("添加")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let raw = this.blacklist_input.read(cx).value().to_string();
                                    let owner = this.owner.downgrade();
                                    let input = this.blacklist_input.clone();
                                    let view = cx.entity().downgrade();
                                    cx.defer_in(window, move |_, window, cx| {
                                        if let Some(owner) = owner.upgrade() {
                                            let result = owner.update(cx, |app, cx| {
                                                app.add_excluded_process(&raw, cx)
                                            });
                                            match result {
                                                Ok(_) => {
                                                    input.update(cx, |s, cx| {
                                                        s.set_value("", window, cx)
                                                    });
                                                }
                                                Err(msg) => {
                                                    let _ = view.update(cx, |v, cx| {
                                                        v.local_error = Some(msg);
                                                        cx.notify();
                                                    });
                                                }
                                            }
                                        }
                                    });
                                })),
                        )
                        .child(
                            Button::new("sd-blacklist-pick")
                                .small()
                                .outline()
                                .label(if picking {
                                    "取消拾取"
                                } else {
                                    "拾取窗口…"
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let owner = this.owner.downgrade();
                                    cx.defer(move |cx| {
                                        if let Some(owner) = owner.upgrade() {
                                            owner.update(cx, |app, cx| {
                                                app.start_blacklist_window_pick(source_hwnd, cx);
                                            });
                                        }
                                    });
                                })),
                        ),
                )
                .child(blacklist_items),
        );

        v_flex()
            .gap_3()
            .w_full()
            .child(form)
            .child(blacklist_box)
            .into_any_element()
    }

    fn render_toolbar_tab(
        &mut self,
        settings: &SelectionDotSettings,
        _theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let smart_on = settings.show_smart_actions;
        let download_on = settings.show_download_action;
        let inline_on = settings.show_inline_results;

        let dynamic_form = Form::horizontal()
            .small()
            .label_width(px(210.0))
            .child(setting_field(
                "sd-smart-btn-help",
                "显示智能识别打开按钮",
                "命中网址、网盘、本地路径、DOI、B站或注册表时动态显示对应打开动作。",
                Switch::new("sd-show-smart")
                    .checked(smart_on)
                    .accessibility_label("显示智能识别打开按钮")
                    .on_change(cx.listener(|this, requested: &bool, _, cx| {
                        let requested = *requested;
                        this.mutate_settings(cx, move |s| s.show_smart_actions = requested);
                    })),
            ))
            .child(setting_field(
                "sd-download-btn-help",
                "显示下载按钮",
                "命中可下载链接或磁力/电驴/FTP 协议时显示下载动作（呼出新建下载确认窗）。",
                Switch::new("sd-show-download")
                    .checked(download_on)
                    .accessibility_label("显示下载按钮")
                    .on_change(cx.listener(|this, requested: &bool, _, cx| {
                        let requested = *requested;
                        this.mutate_settings(cx, move |s| s.show_download_action = requested);
                    })),
            ))
            .child(setting_field(
                "sd-inline-btn-help",
                "显示即时结果胶囊",
                "选中算式、货币金额、颜色值或时间戳时直接展示转换结果并支持一键复制。",
                Switch::new("sd-show-inline")
                    .checked(inline_on)
                    .accessibility_label("显示即时结果胶囊")
                    .on_change(cx.listener(|this, requested: &bool, _, cx| {
                        let requested = *requested;
                        this.mutate_settings(cx, move |s| s.show_inline_results = requested);
                    })),
            ));

        let total = settings.persistent_actions.len();
        let mut actions_list = v_flex().gap_1().w_full();
        for (idx, item) in settings.persistent_actions.iter().enumerate() {
            let kind = item.kind;
            let enabled = item.enabled;
            actions_list = actions_list.child(
                ListItem::new(("sd-action-order", idx)).h(px(32.0)).child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(Label::new(kind.label()).text_sm())
                        .child(
                            h_flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    Button::new(("sd-action-up", idx))
                                        .xsmall()
                                        .outline()
                                        .label("上移")
                                        .disabled(idx == 0)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.mutate_settings(cx, move |s| {
                                                if idx > 0 && idx < s.persistent_actions.len() {
                                                    s.persistent_actions.swap(idx - 1, idx);
                                                }
                                            });
                                        })),
                                )
                                .child(
                                    Button::new(("sd-action-down", idx))
                                        .xsmall()
                                        .outline()
                                        .label("下移")
                                        .disabled(idx + 1 >= total)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.mutate_settings(cx, move |s| {
                                                if idx + 1 < s.persistent_actions.len() {
                                                    s.persistent_actions.swap(idx, idx + 1);
                                                }
                                            });
                                        })),
                                )
                                .child(
                                    Switch::new(("sd-action-switch", idx))
                                        .small()
                                        .checked(enabled)
                                        .accessibility_label(format!("启用{}", kind.label()))
                                        .on_change(cx.listener(
                                            move |this, requested: &bool, _, cx| {
                                                let requested = *requested;
                                                this.mutate_settings(cx, move |s| {
                                                    if let Some(entry) =
                                                        s.persistent_actions.get_mut(idx)
                                                    {
                                                        entry.enabled = requested;
                                                    }
                                                });
                                            },
                                        )),
                                ),
                        ),
                ),
            );
        }

        let translate_form = Form::horizontal()
            .small()
            .label_width(px(210.0))
            .child(setting_field(
                "sd-translate-engine-help",
                "翻译引擎",
                "默认自动主备（Microsoft Edge → Google → MyMemory，免 API Key），走当前网络/代理策略。",
                Select::new(&self.translate_engine_select).accessibility_label("翻译引擎"),
            ))
            .child(setting_field(
                "sd-translate-target-help",
                "目标语言",
                "默认中英自动互译（选中文译英文，选外文译简体中文），也可固定目标语言。",
                Select::new(&self.translate_target_select).accessibility_label("目标语言"),
            ));

        let mut custom_list = v_flex().gap_1().w_full();
        if settings.custom_actions.is_empty() {
            custom_list = custom_list.child(
                Label::new("暂无自定义快捷动作；可一键添加下方常用预设或自定义 %s 网址模板按钮。")
                    .text_xs()
                    .text_color(_theme.text_muted),
            );
        } else {
            for (idx, custom) in settings.custom_actions.iter().enumerate() {
                let id_del = custom.id.clone();
                let enabled = custom.enabled;
                custom_list = custom_list.child(
                    ListItem::new(("sd-custom-action-row", idx))
                        .h(px(36.0))
                        .child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    v_flex()
                                        .min_w_0()
                                        .flex_1()
                                        .child(
                                            Label::new(custom.name.clone())
                                                .text_xs()
                                                .font_semibold(),
                                        )
                                        .child(
                                            Label::new(custom.url_template.clone())
                                                .text_xs()
                                                .text_color(_theme.text_muted)
                                                .truncate(),
                                        ),
                                )
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap_1()
                                        .child(
                                            Switch::new(("sd-custom-enable", idx))
                                                .small()
                                                .checked(enabled)
                                                .accessibility_label(format!("启用{}", custom.name))
                                                .on_change(cx.listener(
                                                    move |this, requested: &bool, _, cx| {
                                                        let requested = *requested;
                                                        this.mutate_settings(cx, move |s| {
                                                            if let Some(a) =
                                                                s.custom_actions.get_mut(idx)
                                                            {
                                                                a.enabled = requested;
                                                            }
                                                        });
                                                    },
                                                )),
                                        )
                                        .child(
                                            Button::new(("sd-custom-delete", idx))
                                                .xsmall()
                                                .ghost()
                                                .label("删除")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    let id_del = id_del.clone();
                                                    this.mutate_settings(cx, move |s| {
                                                        s.custom_actions.retain(|a| a.id != id_del);
                                                    });
                                                })),
                                        ),
                                ),
                        ),
                );
            }
        }

        let mut preset_row = h_flex().items_center().gap_1().flex_wrap();
        for (p_idx, preset) in default_selection_dot_custom_actions()
            .into_iter()
            .enumerate()
        {
            let already = settings
                .custom_actions
                .iter()
                .any(|a| a.url_template == preset.url_template);
            let label = format!("+ {}", preset.name);
            let preset_clone = preset.clone();
            preset_row = preset_row.child(
                Button::new(("sd-custom-preset", p_idx))
                    .xsmall()
                    .outline()
                    .label(label)
                    .disabled(already)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let entry = CustomQuickActionEntry {
                            id: format!("custom-{}", uuid::Uuid::new_v4().simple()),
                            name: preset_clone.name.clone(),
                            url_template: preset_clone.url_template.clone(),
                            enabled: true,
                        };
                        this.local_error = None;
                        this.mutate_settings(cx, move |s| {
                            s.custom_actions.push(entry);
                        });
                    })),
            );
        }

        let add_custom_row = v_flex().gap_2().w_full().child(preset_row).child(
            h_flex()
                .gap_2()
                .w_full()
                .child(
                    div()
                        .w(px(120.0))
                        .child(Input::new(&self.new_custom_name_input)),
                )
                .child(div().flex_1().child(Input::new(&self.new_custom_url_input)))
                .child(
                    Button::new("sd-add-custom-action")
                        .small()
                        .outline()
                        .label("添加动作")
                        .on_click(cx.listener(|this, _, window, cx| {
                            let name = this
                                .new_custom_name_input
                                .read(cx)
                                .value()
                                .trim()
                                .to_owned();
                            let url = this.new_custom_url_input.read(cx).value().trim().to_owned();
                            let entry = CustomQuickActionEntry {
                                id: format!("custom-{}", uuid::Uuid::new_v4().simple()),
                                name,
                                url_template: url,
                                enabled: true,
                            };
                            let owner = this.owner.downgrade();
                            let name_in = this.new_custom_name_input.clone();
                            let url_in = this.new_custom_url_input.clone();
                            cx.defer_in(window, move |_, window, cx| {
                                if let Some(owner) = owner.upgrade() {
                                    let ok = owner.update(cx, |app, cx| {
                                        let mut next = app.settings().clone();
                                        next.custom_actions.push(entry);
                                        app.update_settings(next, cx)
                                    });
                                    if ok {
                                        name_in.update(cx, |s, cx| s.set_value("", window, cx));
                                        url_in.update(cx, |s, cx| s.set_value("", window, cx));
                                    }
                                }
                            });
                        })),
                ),
        );

        v_flex()
            .gap_3()
            .w_full()
            .child(dynamic_form)
            .child(
                GroupBox::new()
                    .outline()
                    .title("常驻动作顺序与开关")
                    .child(actions_list),
            )
            .child(
                GroupBox::new()
                    .outline()
                    .title("免费划词翻译")
                    .child(translate_form),
            )
            .child(
                GroupBox::new()
                    .outline()
                    .title("自定义快捷动作（%s 网址模板按钮）")
                    .child(
                        v_flex()
                            .gap_2()
                            .w_full()
                            .child(custom_list)
                            .child(add_custom_row),
                    ),
            )
            .into_any_element()
    }

    fn render_search_tab(
        &mut self,
        settings: &SelectionDotSettings,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_custom_browser = matches!(
            settings.browser_mode,
            SelectionDotBrowserMode::CustomExecutable { .. }
        );

        let browser_box = GroupBox::new().outline().title("浏览器打开方式").child(
            v_flex()
                .gap_2()
                .w_full()
                .child(Select::new(&self.browser_mode_select).accessibility_label("浏览器打开方式"))
                .when(is_custom_browser, |col| {
                    col.child(
                        h_flex()
                            .gap_2()
                            .w_full()
                            .child(div().flex_1().child(Input::new(&self.browser_path_input)))
                            .child(
                                Button::new("sd-apply-browser-path")
                                    .small()
                                    .outline()
                                    .label("应用路径")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let path = this
                                            .browser_path_input
                                            .read(cx)
                                            .value()
                                            .trim()
                                            .to_owned();
                                        this.local_error = None;
                                        this.mutate_settings(cx, move |s| {
                                            s.browser_mode =
                                                SelectionDotBrowserMode::CustomExecutable { path };
                                        });
                                    })),
                            ),
                    )
                }),
        );

        let engine_count = settings.search_engines.len();
        let mut engine_list = v_flex().gap_1().w_full();
        for (idx, engine) in settings.search_engines.iter().enumerate() {
            let id = engine.id.clone();
            let id_del = engine.id.clone();
            let is_default = settings.default_search_engine_id == engine.id;
            let enabled = engine.enabled;
            engine_list = engine_list.child(
                ListItem::new(("sd-engine-row", idx)).h(px(36.0)).child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            v_flex()
                                .min_w_0()
                                .flex_1()
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap_1()
                                        .child(
                                            Label::new(engine.name.clone())
                                                .text_xs()
                                                .font_semibold(),
                                        )
                                        .when(is_default, |row| {
                                            row.child(Tag::secondary().small().child("默认"))
                                        }),
                                )
                                .child(
                                    Label::new(engine.url_template.clone())
                                        .text_xs()
                                        .text_color(theme.text_muted)
                                        .truncate(),
                                ),
                        )
                        .child(
                            h_flex()
                                .items_center()
                                .gap_1()
                                .when(!is_default && enabled, |row| {
                                    row.child(
                                        Button::new(("sd-engine-default", idx))
                                            .xsmall()
                                            .outline()
                                            .label("设默认")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                let id = id.clone();
                                                this.mutate_settings(cx, move |s| {
                                                    s.default_search_engine_id = id;
                                                });
                                            })),
                                    )
                                })
                                .child(
                                    Switch::new(("sd-engine-enable", idx))
                                        .small()
                                        .checked(enabled)
                                        .accessibility_label(format!("启用{}", engine.name))
                                        .on_change(cx.listener(
                                            move |this, requested: &bool, _, cx| {
                                                let requested = *requested;
                                                this.mutate_settings(cx, move |s| {
                                                    if let Some(e) = s.search_engines.get_mut(idx) {
                                                        e.enabled = requested;
                                                    }
                                                });
                                            },
                                        )),
                                )
                                .child(
                                    Button::new(("sd-engine-delete", idx))
                                        .xsmall()
                                        .ghost()
                                        .label("删除")
                                        .disabled(engine_count <= 1)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let id_del = id_del.clone();
                                            this.mutate_settings(cx, move |s| {
                                                s.search_engines.retain(|e| e.id != id_del);
                                            });
                                        })),
                                ),
                        ),
                ),
            );
        }

        let add_engine_row = v_flex()
            .gap_2()
            .w_full()
            .child(
                h_flex()
                    .gap_2()
                    .w_full()
                    .child(
                        div()
                            .w(px(130.0))
                            .child(Input::new(&self.new_engine_name_input)),
                    )
                    .child(div().flex_1().child(Input::new(&self.new_engine_url_input))),
            )
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("sd-reset-engines")
                            .small()
                            .outline()
                            .label("恢复预设")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.local_error = None;
                                this.mutate_settings(cx, |s| {
                                    s.search_engines = default_selection_dot_search_engines();
                                    s.default_search_engine_id = "bing".into();
                                });
                            })),
                    )
                    .child(
                        Button::new("sd-add-engine")
                            .small()
                            .outline()
                            .label("添加引擎")
                            .on_click(cx.listener(|this, _, window, cx| {
                                let name = this
                                    .new_engine_name_input
                                    .read(cx)
                                    .value()
                                    .trim()
                                    .to_owned();
                                let url =
                                    this.new_engine_url_input.read(cx).value().trim().to_owned();
                                let entry = SearchEngineEntry {
                                    id: format!("custom-{}", uuid::Uuid::new_v4().simple()),
                                    name,
                                    url_template: url,
                                    enabled: true,
                                };
                                let owner = this.owner.downgrade();
                                let name_in = this.new_engine_name_input.clone();
                                let url_in = this.new_engine_url_input.clone();
                                cx.defer_in(window, move |_, window, cx| {
                                    if let Some(owner) = owner.upgrade() {
                                        let ok = owner.update(cx, |app, cx| {
                                            let mut next = app.settings().clone();
                                            next.search_engines.push(entry);
                                            app.update_settings(next, cx)
                                        });
                                        if ok {
                                            name_in.update(cx, |s, cx| s.set_value("", window, cx));
                                            url_in.update(cx, |s, cx| s.set_value("", window, cx));
                                        }
                                    }
                                });
                            })),
                    ),
            );

        v_flex()
            .gap_3()
            .w_full()
            .child(browser_box)
            .child(
                GroupBox::new().outline().title("搜索引擎列表").child(
                    v_flex()
                        .gap_2()
                        .w_full()
                        .child(engine_list)
                        .child(add_engine_row),
                ),
            )
            .into_any_element()
    }

    fn render_recognition_tab(
        &mut self,
        settings: &SelectionDotSettings,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let r = &settings.recognition;
        let default_form = Form::horizontal()
            .small()
            .label_width(px(230.0))
            .child(rec_toggle(
                "sd-rec-cloud",
                "网盘链接 + 自动提取码",
                "识别百度/阿里/夸克/蓝奏/微云/天翼/移动/迅雷网盘；百度自动拼码，其他网盘自动复制提取码。",
                r.cloud_drive,
                cx.listener(|this, v: &bool, _, cx| {
                    let v = *v;
                    this.mutate_settings(cx, move |s| s.recognition.cloud_drive = v);
                }),
            ))
            .child(rec_toggle(
                "sd-rec-web",
                "网页链接与裸域名",
                "识别 http(s):// 链接与常见顶级域裸域名，支持从长句中提取。",
                r.web_url,
                cx.listener(|this, v: &bool, _, cx| {
                    let v = *v;
                    this.mutate_settings(cx, move |s| s.recognition.web_url = v);
                }),
            ))
            .child(rec_toggle(
                "sd-rec-local",
                "本地文件、目录与 file:///",
                "支持盘符路径、%环境变量%、限时 UNC 及中文编码 file:///；选中 .md/.markdown 时直接提供「Markdown 阅读」与「定位文件」。",
                r.local_path,
                cx.listener(|this, v: &bool, _, cx| {
                    let v = *v;
                    this.mutate_settings(cx, move |s| s.recognition.local_path = v);
                }),
            ))
            .child(rec_toggle(
                "sd-rec-dl",
                "下载专用协议（magnet/ed2k/ftp/thunder）",
                "识别常见下载协议链接并显示打开/下载入口。",
                r.download_uri,
                cx.listener(|this, v: &bool, _, cx| {
                    let v = *v;
                    this.mutate_settings(cx, move |s| s.recognition.download_uri = v);
                }),
            ))
            .child(rec_toggle(
                "sd-rec-math",
                "算式实时计算",
                "安全求值四则与括号表达式（兼容 × ÷ （） =），直接预览并点击复制结果。",
                r.arithmetic,
                cx.listener(|this, v: &bool, _, cx| {
                    let v = *v;
                    this.mutate_settings(cx, move |s| s.recognition.arithmetic = v);
                }),
            ))
            .child(rec_toggle(
                "sd-rec-currency",
                "金额汇率换算",
                "复用「汇率换算」缓存汇率，直接显示目标币种换算结果。",
                r.currency,
                cx.listener(|this, v: &bool, _, cx| {
                    let v = *v;
                    this.mutate_settings(cx, move |s| s.recognition.currency = v);
                }),
            ))
            .child(rec_toggle(
                "sd-rec-bili",
                "B站 BV / av 号",
                "识别 BV/av 号并直达 B站视频页。",
                r.bilibili_id,
                cx.listener(|this, v: &bool, _, cx| {
                    let v = *v;
                    this.mutate_settings(cx, move |s| s.recognition.bilibili_id = v);
                }),
            ))
            .child(rec_toggle(
                "sd-rec-doi",
                "论文 DOI 号",
                "识别 10.xxxx/... 格式并直达 doi.org。",
                r.doi,
                cx.listener(|this, v: &bool, _, cx| {
                    let v = *v;
                    this.mutate_settings(cx, move |s| s.recognition.doi = v);
                }),
            ))
            .child(rec_toggle(
                "sd-rec-reg",
                "Windows 注册表路径",
                "写入 Regedit LastKey 后启动注册表编辑器定位到目标项。",
                r.registry_path,
                cx.listener(|this, v: &bool, _, cx| {
                    let v = *v;
                    this.mutate_settings(cx, move |s| s.recognition.registry_path = v);
                }),
            ))
            .child(rec_toggle(
                "sd-rec-ip",
                "IPv4 地址（含端口）",
                "识别局域网或公网 IPv4 并补全 http:// 打开。",
                r.ipv4,
                cx.listener(|this, v: &bool, _, cx| {
                    let v = *v;
                    this.mutate_settings(cx, move |s| s.recognition.ipv4 = v);
                }),
            ))
            .child(rec_toggle(
                "sd-rec-email",
                "电子邮箱",
                "识别邮箱地址并提供 mailto: 发送邮件。",
                r.email,
                cx.listener(|this, v: &bool, _, cx| {
                    let v = *v;
                    this.mutate_settings(cx, move |s| s.recognition.email = v);
                }),
            ))
            .child(rec_toggle(
                "sd-rec-color",
                "颜色值（HEX / RGB）",
                "显示色块预览并一键复制 HEX ↔ RGB 转换值。",
                r.color,
                cx.listener(|this, v: &bool, _, cx| {
                    let v = *v;
                    this.mutate_settings(cx, move |s| s.recognition.color = v);
                }),
            ))
            .child(rec_toggle(
                "sd-rec-ts",
                "Unix 时间戳（10/13 位）",
                "离线转换为本地日期时间并支持点击复制。",
                r.timestamp,
                cx.listener(|this, v: &bool, _, cx| {
                    let v = *v;
                    this.mutate_settings(cx, move |s| s.recognition.timestamp = v);
                }),
            ))
            .child(rec_toggle(
                "sd-rec-decode",
                "编码自动解码预览（URL / Unicode / Base64）",
                "识别 %XX 百分号编码、\\uXXXX Unicode 转义与可读 Base64，直接显示结果胶囊并一键复制。",
                r.encoding_decode,
                cx.listener(|this, v: &bool, _, cx| {
                    let v = *v;
                    this.mutate_settings(cx, move |s| s.recognition.encoding_decode = v);
                }),
            ));

        let opt_in_form = Form::horizontal()
            .small()
            .label_width(px(230.0))
            .child(rec_toggle(
                "sd-rec-courier",
                "快递单号（按需开启）",
                "识别顺丰/圆通/中通等常见前缀单号并打开快递100查询。",
                r.courier,
                cx.listener(|this, v: &bool, _, cx| {
                    let v = *v;
                    this.mutate_settings(cx, move |s| s.recognition.courier = v);
                }),
            ))
            .child(rec_toggle(
                "sd-rec-qq",
                "QQ 号（按需开启）",
                "识别 5–11 位纯数字（已排除 11 位手机号），打开 QQ 会话。",
                r.qq_number,
                cx.listener(|this, v: &bool, _, cx| {
                    let v = *v;
                    this.mutate_settings(cx, move |s| s.recognition.qq_number = v);
                }),
            ))
            .child(rec_toggle(
                "sd-rec-cmd",
                "白名单安全系统命令（按需开启）",
                "仅允许 calc、notepad、taskmgr、control、wt、cmd、powershell 及 ms-settings:*，绝不盲目执行任意文本。",
                r.safe_commands,
                cx.listener(|this, v: &bool, _, cx| {
                    let v = *v;
                    this.mutate_settings(cx, move |s| s.recognition.safe_commands = v);
                }),
            ));

        v_flex()
            .gap_3()
            .w_full()
            .child(
                GroupBox::new()
                    .outline()
                    .title("默认智能识别")
                    .child(default_form),
            )
            .child(
                GroupBox::new()
                    .outline()
                    .title("按需开启（可能与普通数字/文本冲突）")
                    .child(opt_in_form),
            )
            .into_any_element()
    }
}

impl Render for SelectionDotSettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::theme::observe_theme(window, cx);
        let theme = Theme::active(cx);
        let (settings, app_error, hook_warning, picking, paused_remaining_minutes) = {
            let app = self.owner.read(cx);
            (
                app.settings().clone(),
                app.error().map(str::to_owned),
                app.hook_warning().map(str::to_owned),
                app.picking_window(),
                app.paused_remaining_minutes(),
            )
        };
        let error_message = self.local_error.clone().or(app_error);
        let active_tab = self.active_tab;

        let tabs = TabBar::new("selection-dot-settings-tabs")
            .segmented()
            .small()
            .selected_index(active_tab)
            .on_click(cx.listener(|this, ix: &usize, _, cx| {
                this.active_tab = *ix;
                cx.notify();
            }))
            .child(Tab::new().label("常规"))
            .child(Tab::new().label("工具栏"))
            .child(Tab::new().label("搜索引擎"))
            .child(Tab::new().label("智能识别"));

        let tab_body = match active_tab {
            0 => self.render_general_tab(
                &settings,
                paused_remaining_minutes,
                picking,
                theme,
                window,
                cx,
            ),
            1 => self.render_toolbar_tab(&settings, theme, cx),
            2 => self.render_search_tab(&settings, theme, cx),
            _ => self.render_recognition_tab(&settings, cx),
        };

        v_flex()
            .gap_3()
            .w_full()
            .when_some(hook_warning, |col, warning| {
                col.child(Alert::warning("selection-dot-hook-warning", warning))
            })
            .when_some(error_message, |col, err| {
                col.child(Alert::error("selection-dot-settings-error", err))
            })
            .child(tabs)
            .child(tab_body)
    }
}

fn setting_field(
    help_id: &'static str,
    title: &'static str,
    help: &'static str,
    control: impl IntoElement,
) -> Field {
    Field::new()
        .items_center()
        .gap_0()
        .label_fn(move |_, _| {
            div()
                .min_w_0()
                .min_h(ordinary_rem(FEATURE_WINDOW_TITLE_LANE_HEIGHT))
                .flex()
                .items_center()
                .gap_1()
                .text_sm()
                .child(title)
                .child(description_help(help_id, help))
        })
        .child(
            div()
                .w_full()
                .min_h(ordinary_rem(FEATURE_WINDOW_TITLE_LANE_HEIGHT))
                .flex()
                .items_center()
                .justify_end()
                .child(control),
        )
}

fn rec_toggle(
    id: &'static str,
    title: &'static str,
    help: &'static str,
    checked: bool,
    on_change: impl Fn(&bool, &mut Window, &mut gpui_kit::App) + 'static,
) -> Field {
    setting_field(
        id,
        title,
        help,
        Switch::new(SharedString::from(format!("{id}-sw")))
            .small()
            .checked(checked)
            .accessibility_label(title)
            .on_change(on_change),
    )
}
