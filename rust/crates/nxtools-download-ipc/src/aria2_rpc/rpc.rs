use std::time::Instant;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use super::mapping::{self, Aria2RpcContext};

pub const MAX_MULTICALL_ITEMS: usize = 64;

pub const RPC_ERR_PARSE: i64 = -32700;
pub const RPC_ERR_INVALID_REQUEST: i64 = -32600;
pub const RPC_ERR_METHOD_NOT_FOUND: i64 = -32601;
pub const RPC_ERR_INVALID_PARAMS: i64 = -32602;
pub const RPC_ERR_APPLICATION: i64 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
}

impl RpcError {
    pub fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub fn parse_error(message: impl Into<String>) -> Self {
        Self::new(RPC_ERR_PARSE, message)
    }

    pub fn invalid_request(message: impl Into<String>) -> Self {
        Self::new(RPC_ERR_INVALID_REQUEST, message)
    }

    pub fn method_not_found(method: &str) -> Self {
        Self::new(
            RPC_ERR_METHOD_NOT_FOUND,
            format!("Method not found: {method}"),
        )
    }

    pub fn invalid_params(message: impl Into<String>) -> Self {
        Self::new(RPC_ERR_INVALID_PARAMS, message)
    }

    pub fn unauthorized() -> Self {
        Self::new(RPC_ERR_APPLICATION, "Unauthorized")
    }

    pub fn rejected(message: impl Into<String>) -> Self {
        Self::new(RPC_ERR_APPLICATION, message)
    }
}

#[derive(Debug, Clone)]
pub struct RpcDispatchOutcome {
    /// Serialized JSON response body, or `None` when the payload contained only notifications.
    pub response_json: Option<String>,
    /// True when at least one call in the payload passed `token:<secret>` verification.
    pub authenticated: bool,
    /// True when the top-level request had a JSON-RPC protocol/auth/application error.
    pub error_code: Option<i64>,
}

/// Constant-time byte comparison for secret tokens; never short-circuits on content mismatch.
pub fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    let mut diff: usize = left.len() ^ right.len();
    let max_len = left.len().max(right.len());
    for index in 0..max_len {
        let a = left.get(index).copied().unwrap_or(0) as usize;
        let b = right.get(index).copied().unwrap_or(0) as usize;
        diff |= a ^ b;
    }
    diff == 0
}

fn verify_token_value(value: &Value, expected_secret: &str) -> bool {
    let Some(raw) = value.as_str() else {
        return false;
    };
    let Some(candidate) = raw.strip_prefix("token:") else {
        return false;
    };
    constant_time_eq(candidate.as_bytes(), expected_secret.as_bytes())
}

fn is_token_param(value: &Value) -> bool {
    value.as_str().is_some_and(|raw| raw.starts_with("token:"))
}

fn verify_and_strip_token<'a>(
    params: &'a [Value],
    expected_secret: &str,
) -> Result<&'a [Value], RpcError> {
    let Some(first) = params.first() else {
        return Err(RpcError::unauthorized());
    };
    if !verify_token_value(first, expected_secret) {
        return Err(RpcError::unauthorized());
    }
    Ok(&params[1..])
}

fn build_success_response(id: Value, result: Value) -> Value {
    json!({
        "id": id,
        "jsonrpc": "2.0",
        "result": result,
    })
}

fn build_error_response(id: Value, error: RpcError) -> Value {
    json!({
        "id": id,
        "jsonrpc": "2.0",
        "error": {
            "code": error.code,
            "message": error.message,
        }
    })
}

pub fn handle_json_payload(
    ctx: &Aria2RpcContext,
    payload: &[u8],
    secret: &str,
    correlation_id: Uuid,
) -> RpcDispatchOutcome {
    let parsed: Value = match serde_json::from_slice(payload) {
        Ok(value) => value,
        Err(_) => {
            let error = RpcError::parse_error("Parse error");
            let body = build_error_response(Value::Null, error.clone());
            return RpcDispatchOutcome {
                response_json: Some(body.to_string()),
                authenticated: false,
                error_code: Some(error.code),
            };
        }
    };
    handle_json_value(ctx, parsed, secret, correlation_id)
}

pub fn handle_get_rpc_request(
    ctx: &Aria2RpcContext,
    method: &str,
    id: Value,
    params: Vec<Value>,
    secret: &str,
    correlation_id: Uuid,
) -> RpcDispatchOutcome {
    let request = json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": method,
        "params": params,
    });
    handle_json_value(ctx, request, secret, correlation_id)
}

pub fn handle_json_value(
    ctx: &Aria2RpcContext,
    value: Value,
    secret: &str,
    correlation_id: Uuid,
) -> RpcDispatchOutcome {
    match value {
        Value::Object(_) => {
            let (response, authenticated, error_code) =
                dispatch_single_object(ctx, value, secret, correlation_id);
            RpcDispatchOutcome {
                response_json: response.map(|item| item.to_string()),
                authenticated,
                error_code,
            }
        }
        Value::Array(items) => {
            if items.is_empty() {
                let error = RpcError::invalid_request("Invalid Request: empty batch");
                let body = build_error_response(Value::Null, error.clone());
                return RpcDispatchOutcome {
                    response_json: Some(body.to_string()),
                    authenticated: false,
                    error_code: Some(error.code),
                };
            }
            if items.len() > MAX_MULTICALL_ITEMS {
                let error = RpcError::invalid_request(format!(
                    "Batch request exceeds maximum of {MAX_MULTICALL_ITEMS} calls"
                ));
                let body = build_error_response(Value::Null, error.clone());
                return RpcDispatchOutcome {
                    response_json: Some(body.to_string()),
                    authenticated: false,
                    error_code: Some(error.code),
                };
            }
            let mut responses = Vec::with_capacity(items.len());
            let mut any_authenticated = false;
            let mut first_error = None;
            for item in items {
                let (response, authenticated, error_code) =
                    dispatch_single_object(ctx, item, secret, correlation_id);
                any_authenticated |= authenticated;
                if first_error.is_none() {
                    first_error = error_code;
                }
                if let Some(response) = response {
                    responses.push(response);
                }
            }
            RpcDispatchOutcome {
                response_json: if responses.is_empty() {
                    None
                } else {
                    Some(Value::Array(responses).to_string())
                },
                authenticated: any_authenticated,
                error_code: first_error,
            }
        }
        _ => {
            let error = RpcError::invalid_request("Invalid Request");
            let body = build_error_response(Value::Null, error.clone());
            RpcDispatchOutcome {
                response_json: Some(body.to_string()),
                authenticated: false,
                error_code: Some(error.code),
            }
        }
    }
}

fn dispatch_single_object(
    ctx: &Aria2RpcContext,
    value: Value,
    secret: &str,
    correlation_id: Uuid,
) -> (Option<Value>, bool, Option<i64>) {
    let started_at = Instant::now();
    let Some(mut object) = value.as_object().cloned() else {
        let error = RpcError::invalid_request("Invalid Request");
        return (
            Some(build_error_response(Value::Null, error.clone())),
            false,
            Some(error.code),
        );
    };

    let has_id = object.contains_key("id");
    let id = object.remove("id").unwrap_or(Value::Null);
    if has_id && !matches!(id, Value::Null | Value::String(_) | Value::Number(_)) {
        let error = RpcError::invalid_request("Invalid Request: id must be string, number or null");
        return (
            Some(build_error_response(Value::Null, error.clone())),
            false,
            Some(error.code),
        );
    }

    if let Some(version) = object.get("jsonrpc")
        && version.as_str() != Some("2.0")
    {
        let error = RpcError::invalid_request("Invalid Request: unsupported jsonrpc version");
        return (
            has_id.then(|| build_error_response(id, error.clone())),
            false,
            Some(error.code),
        );
    }

    let Some(method) = object
        .remove("method")
        .and_then(|value| value.as_str().map(str::to_owned))
        .filter(|method| !method.is_empty())
    else {
        let error = RpcError::invalid_request("Invalid Request: missing method");
        return (
            has_id.then(|| build_error_response(id, error.clone())),
            false,
            Some(error.code),
        );
    };

    let params = match object.remove("params") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => items,
        Some(_) => {
            let error = RpcError::invalid_params("Invalid params: params must be an array");
            return (
                has_id.then(|| build_error_response(id, error.clone())),
                false,
                Some(error.code),
            );
        }
    };

    let (result, authenticated) = if method == "system.multicall" {
        dispatch_multicall(ctx, &params, secret, correlation_id)
    } else {
        match verify_and_strip_token(&params, secret) {
            Ok(stripped) => (
                mapping::dispatch_method(ctx, &method, stripped, correlation_id),
                true,
            ),
            Err(error) => (Err(error), false),
        }
    };

    let elapsed_ms = started_at.elapsed().as_millis() as u64;
    match result {
        Ok(value) => {
            tracing::info!(
                event = "download.aria2_rpc.call_completed",
                %correlation_id,
                method = %method,
                auth_ok = authenticated,
                elapsed_ms,
                "aria2 RPC method completed"
            );
            (
                has_id.then(|| build_success_response(id, value)),
                authenticated,
                None,
            )
        }
        Err(error) => {
            let code = error.code;
            tracing::warn!(
                event = "download.aria2_rpc.call_failed",
                %correlation_id,
                method = %method,
                auth_ok = authenticated,
                error_code = code,
                elapsed_ms,
                "aria2 RPC method failed"
            );
            (
                has_id.then(|| build_error_response(id, error)),
                authenticated,
                Some(code),
            )
        }
    }
}

fn dispatch_multicall(
    ctx: &Aria2RpcContext,
    params: &[Value],
    secret: &str,
    correlation_id: Uuid,
) -> (Result<Value, RpcError>, bool) {
    let (outer_authorized, calls_value) = match params {
        [first, second] if is_token_param(first) => {
            if !verify_token_value(first, secret) {
                return (Err(RpcError::unauthorized()), false);
            }
            (true, second)
        }
        [only] => (false, only),
        _ => {
            return (
                Err(RpcError::invalid_params(
                    "system.multicall expects an array of method call objects",
                )),
                false,
            );
        }
    };

    let Some(calls) = calls_value.as_array() else {
        return (
            Err(RpcError::invalid_params(
                "system.multicall expects an array of method call objects",
            )),
            outer_authorized,
        );
    };

    if calls.len() > MAX_MULTICALL_ITEMS {
        return (
            Err(RpcError::invalid_params(format!(
                "system.multicall supports at most {MAX_MULTICALL_ITEMS} calls per batch"
            ))),
            outer_authorized,
        );
    }

    if calls.is_empty() && !outer_authorized {
        return (Err(RpcError::unauthorized()), false);
    }

    let mut any_authenticated = outer_authorized;
    let mut results = Vec::with_capacity(calls.len());

    for call in calls {
        let Some(call_obj) = call.as_object() else {
            results.push(json!({
                "code": RPC_ERR_INVALID_REQUEST,
                "message": "Invalid multicall entry",
            }));
            continue;
        };
        let Some(sub_method) = call_obj
            .get("methodName")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
        else {
            results.push(json!({
                "code": RPC_ERR_INVALID_REQUEST,
                "message": "Missing methodName in multicall entry",
            }));
            continue;
        };
        if sub_method == "system.multicall" {
            results.push(json!({
                "code": RPC_ERR_INVALID_REQUEST,
                "message": "Nested system.multicall is not allowed",
            }));
            continue;
        }
        let sub_params: &[Value] = match call_obj.get("params") {
            None | Some(Value::Null) => &[],
            Some(Value::Array(items)) => items.as_slice(),
            Some(_) => {
                results.push(json!({
                    "code": RPC_ERR_INVALID_PARAMS,
                    "message": "Subcall params must be an array",
                }));
                continue;
            }
        };

        let effective_params = if let Some(first) = sub_params.first()
            && is_token_param(first)
        {
            if verify_token_value(first, secret) {
                any_authenticated = true;
                &sub_params[1..]
            } else {
                results.push(json!({
                    "code": RPC_ERR_APPLICATION,
                    "message": "Unauthorized",
                }));
                continue;
            }
        } else if outer_authorized {
            sub_params
        } else {
            results.push(json!({
                "code": RPC_ERR_APPLICATION,
                "message": "Unauthorized",
            }));
            continue;
        };

        match mapping::dispatch_method(ctx, sub_method, effective_params, correlation_id) {
            Ok(value) => results.push(Value::Array(vec![value])),
            Err(error) => results.push(json!({
                "code": error.code,
                "message": error.message,
            })),
        }
    }

    (Ok(Value::Array(results)), any_authenticated)
}
