use super::*;
use nxtools_network::{
    ResolvedSystemProxy as NetworkResolvedSystemProxy, SystemPacFuture, SystemPacResolver,
    SystemProxyRouteDecision as NetworkProxyDecision,
};
use nxtools_protocol::system_proxy::{
    ResolveSystemProxyForUrlCommand, ResolvedSystemProxy as ProtocolResolvedSystemProxy,
    SystemProxyRouteDecision as ProtocolProxyDecision, SystemProxySnapshot,
};
use std::sync::Arc;
use std::time::Duration;

const PAC_RESOLVE_IPC_TIMEOUT: Duration = Duration::from_secs(4);
const MAX_PAC_RESULT_JSON_BYTES: usize = 16 * 1024;

pub(crate) struct PlatformPacResolver {
    platform: Arc<PlatformBridge>,
}

impl PlatformPacResolver {
    #[allow(dead_code)]
    pub(crate) fn new(platform: Arc<PlatformBridge>) -> Self {
        Self { platform }
    }

    #[allow(dead_code)]
    pub(crate) fn from_bridge(platform: &PlatformBridge) -> Self {
        Self {
            platform: platform.archive_client_bridge(),
        }
    }
}

impl SystemPacResolver for PlatformPacResolver {
    fn resolve_for_url<'a>(&'a self, target_url: &'a str) -> SystemPacFuture<'a> {
        let command = ResolveSystemProxyForUrlCommand {
            target_url: target_url.to_owned(),
        };
        Box::pin(async move {
            if !command.is_valid() || !self.platform.is_connected() {
                return None;
            }
            let correlation_id = uuid::Uuid::new_v4();
            let started = Instant::now();
            let result = match self
                .platform
                .request_command_correlated(
                    PlatformCommand::ResolveSystemProxyForUrl(command),
                    correlation_id,
                    PAC_RESOLVE_IPC_TIMEOUT,
                )
                .await
            {
                Ok(result) => result,
                Err(error) => {
                    warn!(
                        event = "system.proxy.pac_resolve",
                        %correlation_id,
                        success = false,
                        error = %error,
                        elapsed_ms = started.elapsed().as_millis(),
                        "platform PAC resolution transport failed"
                    );
                    return None;
                }
            };
            let parsed = result
                .success
                .then(|| {
                    result
                        .data
                        .as_deref()
                        .filter(|data| data.len() <= MAX_PAC_RESULT_JSON_BYTES)
                        .and_then(|data| {
                            serde_json::from_str::<ProtocolResolvedSystemProxy>(data).ok()
                        })
                        .filter(ProtocolResolvedSystemProxy::is_bounded)
                })
                .flatten();
            let Some(resolved) = parsed else {
                warn!(
                    event = "system.proxy.pac_resolve",
                    %correlation_id,
                    success = false,
                    native_error_code = ?result.native_error_code,
                    elapsed_ms = started.elapsed().as_millis(),
                    "platform PAC resolution failed or returned invalid payload"
                );
                return None;
            };
            let decision = match resolved.decision {
                ProtocolProxyDecision::Direct => NetworkProxyDecision::Direct,
                ProtocolProxyDecision::Proxy => NetworkProxyDecision::Proxy,
            };
            tracing::debug!(
                event = "system.proxy.pac_resolve",
                %correlation_id,
                success = true,
                source = %resolved.source,
                endpoint_count = resolved.endpoints.len(),
                fallback_direct = resolved.fallback_direct,
                elapsed_ms = started.elapsed().as_millis(),
                "platform PAC resolution completed"
            );
            Some(NetworkResolvedSystemProxy {
                decision,
                endpoints: resolved.endpoints,
                fallback_direct: resolved.fallback_direct,
                source: resolved.source,
            })
        })
    }
}

pub(super) struct PendingProxySnapshot {
    pub(super) id: uuid::Uuid,
    view: WeakEntity<NetworkSettingsView>,
    window: Option<AnyWindowHandle>,
    generation: u64,
    started: Instant,
}
impl NetworkSettingsApplication {
    pub(super) fn request_system_proxy(
        &mut self,
        view: WeakEntity<NetworkSettingsView>,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        if !view.upgrade().is_some_and(|view| {
            let view = view.read(cx);
            view.mode == NetworkProxyMode::System && view.proxy_generation == generation
        }) {
            return;
        }
        let id = uuid::Uuid::new_v4();
        self.pending_proxy_snapshot = Some(PendingProxySnapshot {
            id,
            view,
            window: self.window,
            generation,
            started: Instant::now(),
        });
        info!(event="system.proxy.snapshot.accepted", correlation_id=%id, generation);
        let queued = self.platform.as_ref().is_some_and(|platform| {
            platform
                .send_command_with_id(PlatformCommand::ReadSystemProxy, id)
                .is_ok()
        });
        if !queued {
            self.complete_system_proxy(id, None, cx);
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(5))
                .await;
            let _ = this.update(cx, |owner, cx| owner.complete_system_proxy(id, None, cx));
        })
        .detach();
    }
    pub(super) fn complete_system_proxy(
        &mut self,
        id: uuid::Uuid,
        snapshot: Option<SystemProxySnapshot>,
        cx: &mut Context<Self>,
    ) {
        if self
            .pending_proxy_snapshot
            .as_ref()
            .is_none_or(|pending| pending.id != id)
        {
            return;
        }
        let pending = self
            .pending_proxy_snapshot
            .take()
            .expect("matching snapshot");
        let snapshot = snapshot.filter(SystemProxySnapshot::is_bounded);
        info!(event="system.proxy.snapshot.terminal", correlation_id=%id, success=snapshot.is_some(), elapsed_ms=pending.started.elapsed().as_millis());
        if self.window != pending.window {
            return;
        }
        let Some(source) = pending.window else {
            return;
        };
        cx.defer(move |cx| {
            let _ = source.update(cx, |_, window, cx| {
                let _ = pending.view.update(cx, |view, cx| {
                    if view.mode != NetworkProxyMode::System
                        || view.proxy_generation != pending.generation
                        || !view.proxy_loading
                    {
                        return;
                    }
                    view.proxy_loading = false;
                    view.proxy_rows = snapshot
                        .as_ref()
                        .map(|snapshot| {
                            snapshot
                                .endpoints
                                .iter()
                                .map(|endpoint| {
                                    let host = cx.new(|cx| {
                                        InputState::new(window, cx)
                                            .default_value(endpoint.host.clone())
                                    });
                                    let port = cx.new(|cx| {
                                        InputState::new(window, cx)
                                            .default_value(endpoint.port.to_string())
                                    });
                                    (endpoint.protocol.clone(), host, port)
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    view.proxy_snapshot = snapshot;
                    view.proxy_read_failed = view.proxy_snapshot.is_none();
                    cx.notify();
                });
            });
        });
    }
}
impl NetworkSettingsView {
    pub(super) fn select_proxy_mode(&mut self, mode: NetworkProxyMode, cx: &mut Context<Self>) {
        self.mode = mode;
        self.error = None;
        self.proxy_generation = self.proxy_generation.wrapping_add(1);
        self.proxy_loading = mode == NetworkProxyMode::System;
        self.proxy_snapshot = None;
        self.proxy_rows.clear();
        self.proxy_read_failed = false;
        if self.proxy_loading {
            let application = self.application.clone();
            let view = cx.entity().downgrade();
            let generation = self.proxy_generation;
            cx.defer(move |cx| {
                application.update(cx, |owner, cx| {
                    owner.request_system_proxy(view, generation, cx)
                })
            });
        }
        cx.notify();
    }
    pub(super) fn render_system_proxy(&self, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let mut body = div()
            .debug_selector(|| "network-settings-system-proxy".into())
            .flex()
            .flex_col()
            .gap_2();
        let message = if self.proxy_loading {
            "正在读取系统代理…"
        } else if self.proxy_read_failed {
            "无法读取系统代理，请点击重试或检查系统网络配置。"
        } else if let Some(snapshot) = &self.proxy_snapshot {
            let has_pac = snapshot.pac_configured || snapshot.auto_config_url.is_some();
            if snapshot.auto_detect && snapshot.auto_config_url.is_some() {
                "系统启用了自动代理（WPAD 自动检测 + PAC 脚本），实际代理将按目标地址自动求值。"
            } else if snapshot.auto_config_url.is_some() {
                "系统启用了 PAC 自动代理脚本，实际代理将按目标地址自动求值。"
            } else if snapshot.auto_detect {
                "系统启用了 WPAD 自动检测代理，实际代理将按目标地址自动求值。"
            } else if has_pac {
                "系统启用了自动代理配置（PAC / 自动检测），实际地址可能随目标变化。"
            } else if snapshot.endpoints.is_empty() {
                "系统未设置静态代理。"
            } else {
                ""
            }
        } else {
            "系统代理尚未读取。"
        };
        if !message.is_empty() {
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        gpui_kit::component::label::Label::new(message)
                            .text_sm()
                            .text_color(if self.proxy_read_failed {
                                self.theme.danger
                            } else {
                                self.theme.text_secondary
                            }),
                    )
                    .when(self.proxy_read_failed, |row| {
                        row.child(
                            action_button("network-settings-system-proxy-retry", "重新读取")
                                .outline()
                                .small()
                                .disabled(self.saving)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if !this.saving {
                                        this.select_proxy_mode(NetworkProxyMode::System, cx);
                                    }
                                })),
                        )
                    }),
            );
        }
        if !self.proxy_loading
            && let Some(snapshot) = &self.proxy_snapshot
        {
            let has_pac = snapshot.pac_configured || snapshot.auto_config_url.is_some();
            if snapshot.auto_detect || has_pac {
                let mut meta = div()
                    .debug_selector(|| "network-settings-system-pac-meta".into())
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap_2();
                if snapshot.auto_detect {
                    meta = meta.child(Tag::info().small().child("WPAD 自动检测"));
                }
                if has_pac {
                    meta = meta.child(Tag::info().small().child("PAC 脚本"));
                }
                if let Some(pac_url) = snapshot.auto_config_url.as_deref() {
                    meta = meta.child(
                        div()
                            .debug_selector(|| "network-settings-system-pac-url".into())
                            .child(
                                gpui_kit::component::label::Label::new(format!(
                                    "脚本地址：{pac_url}"
                                ))
                                .text_xs()
                                .text_color(self.theme.text_secondary),
                            ),
                    );
                }
                body = body.child(meta);
            }
        }
        for (protocol, host, port) in &self.proxy_rows {
            body = body.child(
                Form::vertical()
                    .small()
                    .columns(4)
                    .child(
                        Field::new()
                            .col_span(3)
                            .label(format!("代理地址（{protocol}）"))
                            .child(Input::new(host).disabled(true)),
                    )
                    .child(
                        Field::new()
                            .label("端口")
                            .child(Input::new(port).disabled(true)),
                    ),
            );
        }
        body.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nxtools_ipc::platform_bridge;
    use nxtools_protocol::PlatformCommandResult;

    #[tokio::test]
    async fn platform_pac_resolver_roundtrips_correlated_result_and_handles_disconnect() {
        let (bridge, server) = platform_bridge(4);
        let resolver = PlatformPacResolver::from_bridge(&bridge);

        // Disconnected bridge returns None cleanly without blocking.
        assert!(
            resolver
                .resolve_for_url("https://example.com/archive.zip")
                .await
                .is_none()
        );

        server.set_connected_for_contract_test(true);
        let fut = resolver.resolve_for_url("https://example.com/archive.zip");
        let server_task = std::thread::spawn(move || {
            let envelope = loop {
                if let Ok(env) = server.try_receive_command_for_contract_test() {
                    break env;
                }
                std::thread::sleep(Duration::from_millis(5));
            };
            assert!(envelope.correlation_id.is_some());
            server
                .route_command_result_for_contract_test(
                    envelope.id,
                    PlatformCommandResult {
                        success: true,
                        error: None,
                        native_error_code: None,
                        data: Some(
                            r#"{"decision":"proxy","endpoints":["socks5h://127.0.0.1:1080"],"fallback_direct":true,"source":"pac_url"}"#
                                .into(),
                        ),
                    },
                )
                .expect("route pac result");
        });

        let resolved = fut.await.expect("resolved pac result");
        server_task.join().expect("join server task");
        assert_eq!(resolved.decision, NetworkProxyDecision::Proxy);
        assert_eq!(resolved.endpoints, vec!["socks5h://127.0.0.1:1080"]);
        assert!(resolved.fallback_direct);
        assert_eq!(resolved.source, "pac_url");
    }
}
