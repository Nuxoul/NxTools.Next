//! Currency runtime on the existing clipboard owner; effects cross owners on a later turn.
use super::*;
use crate::tools::currency::{self, Amount, CurrencyNames, RateSnapshot};

#[derive(Default)]
pub(super) struct CurrencyState {
    pub rates: Option<RateSnapshot>,
    pub pending: Option<uuid::Uuid>,
    pub error: Option<&'static str>,
    initialized: bool,
    generation: u64,
    capture_serial: u64,
    last_attempt: i64,
    network: Option<nxtools_network::NetworkPolicy>,
    queued: Option<(CurrencyNoticeToken, Vec<Amount>)>,
    daily_task: Option<gpui_kit::Task<()>>,
    suppressed_copy: Option<(String, Instant)>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
struct CurrencyNoticeToken {
    generation: u64,
    capture_serial: u64,
    pause_generation: u64,
}
#[derive(Clone, Default)]
pub(crate) struct CurrencyStatus {
    pub enabled: bool,
    pub target: String,
    pub yen_symbol_currency: nxtools_core::YenSymbolCurrency,
    pub busy: bool,
    pub date: Option<String>,
    pub updated_at: Option<String>,
    pub provider: Option<String>,
    pub error: Option<&'static str>,
    pub stale: bool,
}
impl ClipboardApplication {
    #[cfg(test)]
    pub(crate) fn currency_fixture_refresh_state(
        &mut self,
        busy: bool,
        error: Option<&'static str>,
        cx: &mut Context<Self>,
    ) {
        self.currency.pending = busy.then(uuid::Uuid::new_v4);
        self.currency.error = error;
        cx.notify();
    }
    #[cfg(test)]
    pub(crate) fn currency_fixture_apply_rates(
        &mut self,
        rates: RateSnapshot,
        cx: &mut Context<Self>,
    ) {
        rates
            .validate(nxtools_ipc::unix_time_ms())
            .expect("valid fixture rates");
        let id = uuid::Uuid::new_v4();
        self.currency.pending = Some(id);
        self.finish_currency_refresh(id, Ok((rates, true)), Instant::now(), cx);
    }
    pub(crate) fn currency_catalog(&self) -> &CurrencyNames {
        match &self.currency.rates {
            Some(rates) => rates.catalog(),
            None => currency::bundled_catalog(),
        }
    }
    pub(crate) fn currency_catalog_revision(&self) -> (u32, i64) {
        self.currency
            .rates
            .as_ref()
            .map_or((0, 0), |rates| (rates.version, rates.fetched_at))
    }
    pub(crate) fn currency_snapshot_for_tools(
        &self,
    ) -> (
        Option<RateSnapshot>,
        String,
        nxtools_core::YenSymbolCurrency,
    ) {
        let settings = &self.config.clipboard.currency_conversion;
        (
            self.currency.rates.clone(),
            settings.target.clone(),
            settings.yen_symbol_currency,
        )
    }
    pub(crate) fn currency_status(&self) -> CurrencyStatus {
        let settings = &self.config.clipboard.currency_conversion;
        CurrencyStatus {
            enabled: settings.enabled,
            target: settings.target.clone(),
            yen_symbol_currency: settings.yen_symbol_currency,
            busy: self.currency.pending.is_some(),
            date: self.currency.rates.as_ref().map(|rates| rates.date.clone()),
            updated_at: self
                .currency
                .rates
                .as_ref()
                .and_then(|rates| chrono::DateTime::from_timestamp_millis(rates.fetched_at))
                .map(|date| {
                    date.with_timezone(&chrono::Local)
                        .format("%m-%d %H:%M")
                        .to_string()
                }),
            provider: self
                .currency
                .rates
                .as_ref()
                .map(|rates| rates.provider.clone()),
            error: self.currency.error,
            stale: self
                .currency
                .rates
                .as_ref()
                .is_some_and(|rates| rates.stale(nxtools_ipc::unix_time_ms())),
        }
    }
    pub(crate) fn bind_currency_network(
        &mut self,
        policy: nxtools_network::NetworkPolicy,
        cx: &mut Context<Self>,
    ) {
        self.currency.network = Some(policy);
        self.initialize_currency_cache(cx);
    }
    fn currency_cache_path(&self) -> PathBuf {
        self.config_path.with_file_name("currency-rates-v2.json")
    }
    fn initialize_currency_cache(&mut self, cx: &mut Context<Self>) {
        if self.currency.initialized {
            return;
        }
        self.currency.initialized = true;
        let path = self.currency_cache_path();
        let legacy_path = self.config_path.with_file_name("currency-rates-v1.json");
        cx.spawn(async move |owner, cx| {
            let rates = cx
                .background_executor()
                .spawn(async move {
                    let now = nxtools_ipc::unix_time_ms();
                    currency::load_cache(&path, now)
                        .or_else(|| currency::load_cache(&legacy_path, now))
                })
                .await;
            let _ = owner.update(cx, |owner, cx| {
                if owner.currency.rates.is_none() {
                    owner.currency.rates = rates;
                }
                if owner.config.clipboard.currency_conversion.enabled {
                    owner.refresh_currency_rates(false, cx);
                    owner.schedule_currency_daily(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(crate) fn set_currency_settings(
        &mut self,
        enabled: bool,
        target: String,
        cx: &mut Context<Self>,
    ) {
        let yen_symbol_currency = self
            .config
            .clipboard
            .currency_conversion
            .yen_symbol_currency;
        self.set_currency_settings_with_yen(enabled, target, yen_symbol_currency, cx);
    }
    pub(crate) fn set_currency_yen_symbol(
        &mut self,
        yen_symbol_currency: nxtools_core::YenSymbolCurrency,
        cx: &mut Context<Self>,
    ) {
        let current = self.config.clipboard.currency_conversion.clone();
        self.set_currency_settings_with_yen(
            current.enabled,
            current.target,
            yen_symbol_currency,
            cx,
        );
    }
    fn set_currency_settings_with_yen(
        &mut self,
        enabled: bool,
        target: String,
        yen_symbol_currency: nxtools_core::YenSymbolCurrency,
        cx: &mut Context<Self>,
    ) {
        let target = target.trim().to_ascii_uppercase();
        if !self.currency_catalog().contains_key(&target)
            && target != self.config.clipboard.currency_conversion.target
        {
            return;
        }
        match AppConfig::update_section(&self.config_path, |config| {
            config.clipboard.currency_conversion = nxtools_core::CurrencyConversionSettings {
                enabled,
                target,
                yen_symbol_currency,
            };
        }) {
            Ok(merged) => {
                self.config.clipboard.currency_conversion = merged.clipboard.currency_conversion;
                self.currency.generation = self.currency.generation.wrapping_add(1);
                self.invalidate_currency_capture();
                self.currency.error = None;
                self.currency.daily_task = None;
                if enabled {
                    self.refresh_currency_rates(false, cx);
                    self.schedule_currency_daily(cx);
                }
            }
            Err(_) => self.currency.error = Some("设置保存失败，请重试"),
        }
        cx.notify();
    }
    fn schedule_currency_daily(&mut self, cx: &mut Context<Self>) {
        self.currency.daily_task = Some(cx.spawn(async move |owner, cx| {
            cx.background_executor()
                .timer(Duration::from_secs(24 * 60 * 60))
                .await;
            let _ = owner.update(cx, |owner, cx| {
                if owner.config.clipboard.currency_conversion.enabled {
                    owner.refresh_currency_rates(false, cx);
                    owner.schedule_currency_daily(cx);
                }
            });
        }));
    }
    pub(crate) fn refresh_currency_rates(&mut self, manual: bool, cx: &mut Context<Self>) {
        if self.currency.pending.is_some() {
            return;
        }
        let now = nxtools_ipc::unix_time_ms();
        if !manual
            && (self
                .currency
                .rates
                .as_ref()
                .is_some_and(|rates| !rates.refresh_due(now))
                || now.saturating_sub(self.currency.last_attempt) < 60_000)
        {
            return;
        }
        let Some(policy) = self
            .currency
            .network
            .clone()
            .or_else(|| nxtools_network::NetworkPolicy::new(self.config.network.clone()).ok())
        else {
            self.currency.error = Some("网络设置不可用");
            cx.notify();
            return;
        };
        let Ok(route) = policy.snapshot() else {
            self.currency.error = Some("网络设置不可用");
            cx.notify();
            return;
        };
        let id = uuid::Uuid::new_v4();
        self.currency.pending = Some(id);
        self.currency.last_attempt = now;
        self.currency.error = None;
        let path = self.currency_cache_path();
        let started = Instant::now();
        info!(event="tools.currency.refresh_started",correlation_id=%id,manual,"currency rates refresh accepted");
        cx.spawn(async move |owner, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let runtime = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .map_err(|_| "runtime")?;
                    let rates = runtime.block_on(currency::fetch_rates(route, now, id))?;
                    let saved = currency::save_cache(&path, &rates).is_ok();
                    Ok::<_, &'static str>((rates, saved))
                })
                .await;
            let _ = owner.update(cx, |owner, cx| {
                owner.finish_currency_refresh(id, result, started, cx)
            });
        })
        .detach();
        cx.notify();
    }
    fn finish_currency_refresh(
        &mut self,
        id: uuid::Uuid,
        result: Result<(RateSnapshot, bool), &'static str>,
        started: Instant,
        cx: &mut Context<Self>,
    ) {
        if self.currency.pending != Some(id) {
            return;
        }
        self.currency.pending = None;
        let failure = result.as_ref().err().copied();
        match result {
            Ok((rates, saved)) => {
                self.currency.rates = Some(rates);
                self.currency.error =
                    (!saved).then_some("汇率已更新，但缓存保存失败；重启后需重试");
            }
            Err(_) => {
                self.currency.error = Some(if self.currency.rates.is_some() {
                    "汇率更新失败，已保留上次有效数据，请重试"
                } else {
                    "汇率更新失败，暂无可用数据，请重试"
                })
            }
        }
        info!(event="tools.currency.refresh_completed",correlation_id=%id,success=failure.is_none(),failure_kind=failure.unwrap_or("none"),rate_count=self.currency.rates.as_ref().map_or(0,|rates|rates.rates.len()),elapsed_ms=started.elapsed().as_millis(),"currency rates terminal result");
        if let Some((token, amounts)) = self.currency.queued.take()
            && self.currency_notice_is_current(token)
        {
            self.notify_currency_amounts(amounts, cx);
        }
        cx.notify();
    }
    pub(super) fn invalidate_currency_capture(&mut self) {
        self.currency.capture_serial = self.currency.capture_serial.wrapping_add(1);
        self.currency.queued = None;
    }
    fn currency_notice_token(&self) -> CurrencyNoticeToken {
        CurrencyNoticeToken {
            generation: self.currency.generation,
            capture_serial: self.currency.capture_serial,
            pause_generation: self.capture_pause.generation,
        }
    }
    fn currency_notice_is_current(&self, token: CurrencyNoticeToken) -> bool {
        token == self.currency_notice_token()
            && self.config.clipboard.enabled
            && self.config.clipboard.currency_conversion.enabled
            && !self.capture_pause.blocks(nxtools_ipc::unix_time_ms())
    }
    pub(crate) fn copy_currency_result(&mut self, text: String, cx: &mut Context<Self>) {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        let correlation_id = uuid::Uuid::new_v4();
        let line_count = trimmed.lines().count();
        self.arm_action_capture_suppression(
            correlation_id,
            ClipboardAction::CopyOnly,
            SuppressedWritePayload::Text(text.clone()),
        );
        self.currency.suppressed_copy = Some((trimmed.to_owned(), Instant::now()));
        let sent = self
            .platform
            .send_command_with_id_correlated(
                PlatformCommand::PasteText(nxtools_protocol::PasteTextCommand {
                    text,
                    paste_after_write: false,
                    target_window_handle: 0,
                    target_focus_window_handle: 0,
                }),
                correlation_id,
                correlation_id,
            )
            .is_ok();
        if !sent {
            if self
                .capture_suppression
                .as_ref()
                .is_some_and(|s| s.command_id == Some(correlation_id))
            {
                self.capture_suppression = None;
            }
            self.currency.suppressed_copy = None;
        }
        info!(
            event = "tools.currency.copy_result",
            correlation_id = %correlation_id,
            success = sent,
            line_count,
            "currency conversion result copy dispatched"
        );
        cx.notify();
    }
    pub(super) fn handle_currency_capture(&mut self, text: &str, cx: &mut Context<Self>) {
        if !self.currency_notice_is_current(self.currency_notice_token()) {
            return;
        }
        if let Some((suppressed, at)) = &self.currency.suppressed_copy {
            let elapsed = at.elapsed();
            if elapsed <= Duration::from_secs(5) && text.trim() == suppressed {
                self.currency.suppressed_copy = None;
                return;
            }
            if elapsed > Duration::from_secs(5) {
                self.currency.suppressed_copy = None;
            }
        }
        let yen_currency = self
            .config
            .clipboard
            .currency_conversion
            .yen_symbol_currency;
        let Some(amounts) =
            currency::parse_amounts_with_yen(text, self.currency_catalog(), yen_currency)
        else {
            return;
        };
        let target = &self.config.clipboard.currency_conversion.target;
        if amounts.iter().all(|amount| &amount.currency == target) {
            return;
        }
        if self.currency.rates.is_some() {
            self.notify_currency_amounts(amounts, cx);
            self.refresh_currency_rates(false, cx);
        } else {
            self.currency.queued = Some((self.currency_notice_token(), amounts));
            self.refresh_currency_rates(false, cx);
            if self.currency.pending.is_none() {
                self.currency.queued = None;
                self.notify_currency_message(
                    "暂无可用汇率，请在汇率换算设置中更新数据".into(),
                    None,
                    cx,
                );
            }
        }
    }
    fn notify_currency_amounts(&self, amounts: Vec<Amount>, cx: &mut Context<Self>) {
        let target = &self.config.clipboard.currency_conversion.target;
        match &self.currency.rates {
            Some(rates) => {
                match rates.format_conversion(&amounts, target, nxtools_ipc::unix_time_ms()) {
                    Some((message, copy_text)) => {
                        self.notify_currency_message(message, Some(copy_text), cx);
                    }
                    None => self.notify_currency_message(
                        "当前汇率数据不含所需币种，请更新数据后重试".into(),
                        None,
                        cx,
                    ),
                }
            }
            None => self.notify_currency_message(
                "暂无可用汇率，请在汇率换算设置中更新数据".into(),
                None,
                cx,
            ),
        }
    }
    fn notify_currency_message(
        &self,
        message: String,
        copy_text: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let owner = cx.entity().downgrade();
        let token = self.currency_notice_token();
        let notifications = self.notifications.clone();
        let id = format!("tools.currency.{}", uuid::Uuid::new_v4());
        cx.defer(move |cx| {
            if owner
                .upgrade()
                .is_some_and(|owner| owner.read(cx).currency_notice_is_current(token))
            {
                let mut note = crate::notifications::AppNotification::new(
                    id,
                    crate::notifications::NotificationLevel::Info,
                    "汇率换算",
                    message,
                );
                if let Some(copy_text) = copy_text {
                    let owner_for_copy = owner.clone();
                    note = note.actions(vec![crate::notifications::NotificationAction::new(
                        "复制结果",
                        move |_, cx| {
                            let owner_for_copy = owner_for_copy.clone();
                            let copy_text = copy_text.clone();
                            cx.defer(move |cx| {
                                if let Some(owner) = owner_for_copy.upgrade() {
                                    owner.update(cx, |owner, cx| {
                                        owner.copy_currency_result(copy_text, cx);
                                    });
                                }
                            });
                        },
                    )]);
                }
                notifications.update(cx, |center, cx| center.push(note, cx));
            }
        });
    }
}

#[cfg(test)]
#[path = "currency_tests.rs"]
mod tests;
