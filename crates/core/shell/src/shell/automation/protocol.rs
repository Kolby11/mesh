//! JSON-RPC 2.0 framing of the automation socket
//! (docs/spec/11-automation-ipc.md §1).

use serde_json::{Value, json};

/// Semver of the protocol. A client of the same major version is served.
pub(in crate::shell) const PROTOCOL_VERSION: &str = "1.0";
const PROTOCOL_MAJOR: &str = "1";

pub(super) const PARSE_ERROR: i64 = -32700;
pub(super) const INVALID_REQUEST: i64 = -32600;
pub(super) const METHOD_NOT_FOUND: i64 = -32601;
pub(super) const INVALID_PARAMS: i64 = -32602;
/// Every refusal the shell itself makes; `data.kind` tells them apart.
pub(super) const REFUSED: i64 = -32000;

#[derive(Debug, Clone, PartialEq)]
pub(in crate::shell) struct RpcError {
    pub(super) code: i64,
    pub(in crate::shell) kind: &'static str,
    pub(super) message: String,
}

impl RpcError {
    pub(super) fn new(code: i64, kind: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            kind,
            message: message.into(),
        }
    }

    pub(super) fn refused(kind: &'static str, message: impl Into<String>) -> Self {
        Self::new(REFUSED, kind, message)
    }

    pub(super) fn params(message: impl Into<String>) -> Self {
        Self::new(INVALID_PARAMS, "invalid_params", message)
    }

    pub(super) fn shutting_down() -> Self {
        Self::refused("shutting_down", "the shell is shutting down")
    }

    pub(super) fn to_json(&self) -> Value {
        json!({
            "code": self.code,
            "message": self.message,
            "data": { "kind": self.kind },
        })
    }
}

pub(in crate::shell) type RpcResult = Result<Value, RpcError>;

/// One well-formed request. `id` is `None` for a client notification, which
/// is run but never answered.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Request {
    pub(super) id: Option<Value>,
    pub(super) method: String,
    pub(super) params: Value,
}

/// Parse one line. The error carries the id to answer with, `null` when the
/// line does not reveal one.
pub(super) fn parse_request(line: &[u8]) -> Result<Request, (Value, RpcError)> {
    let value: Value = serde_json::from_slice(line).map_err(|error| {
        (
            Value::Null,
            RpcError::new(PARSE_ERROR, "parse_error", format!("not JSON: {error}")),
        )
    })?;
    let Value::Object(mut fields) = value else {
        return Err((
            Value::Null,
            RpcError::new(
                INVALID_REQUEST,
                "invalid_request",
                "a request is one JSON object; batches are not supported",
            ),
        ));
    };
    let id = fields.remove("id");
    let reply_id = match &id {
        Some(id @ (Value::String(_) | Value::Number(_))) => id.clone(),
        _ => Value::Null,
    };
    let invalid = |message: &str| {
        (
            reply_id.clone(),
            RpcError::new(INVALID_REQUEST, "invalid_request", message),
        )
    };
    if fields.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Err(invalid("\"jsonrpc\" must be \"2.0\""));
    }
    if id.is_some() && reply_id.is_null() {
        return Err(invalid("\"id\" must be a string or a number"));
    }
    let Some(Value::String(method)) = fields.remove("method") else {
        return Err(invalid("\"method\" must be a string"));
    };
    let params = match fields.remove("params") {
        None => json!({}),
        Some(params @ Value::Object(_)) => params,
        Some(_) => {
            return Err((reply_id, RpcError::params("\"params\" must be an object")));
        }
    };
    Ok(Request { id, method, params })
}

pub(super) fn response_line(id: &Value, result: &RpcResult) -> String {
    let message = match result {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err(error) => json!({ "jsonrpc": "2.0", "id": id, "error": error.to_json() }),
    };
    message.to_string() + "\n"
}

pub(super) fn notification_line(method: &str, params: &Value) -> String {
    json!({ "jsonrpc": "2.0", "method": method, "params": params }).to_string() + "\n"
}

/// Whether a client speaking `version` can be served.
pub(super) fn supports_protocol(version: &str) -> bool {
    let mut parts = version.split('.');
    parts.next() == Some(PROTOCOL_MAJOR) && parts.all(|part| part.parse::<u32>().is_ok())
}

/// The string parameter `name`.
pub(super) fn text<'a>(params: &'a Value, name: &str) -> Result<&'a str, RpcError> {
    params
        .get(name)
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .ok_or_else(|| RpcError::params(format!("\"{name}\" must be a non-empty string")))
}

pub(super) fn optional_text<'a>(
    params: &'a Value,
    name: &str,
) -> Result<Option<&'a str>, RpcError> {
    match params.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(_) => text(params, name).map(Some),
    }
}

pub(super) fn flag(params: &Value, name: &str) -> Result<bool, RpcError> {
    match params.get(name) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(flag)) => Ok(*flag),
        Some(_) => Err(RpcError::params(format!("\"{name}\" must be a boolean"))),
    }
}

/// Refuse parameters the method does not define, so a misspelt one is not
/// silently ignored.
pub(super) fn only(params: &Value, known: &[&str]) -> Result<(), RpcError> {
    let unknown = params
        .as_object()
        .into_iter()
        .flat_map(|fields| fields.keys())
        .find(|field| !known.contains(&field.as_str()));
    match unknown {
        None => Ok(()),
        Some(field) => Err(RpcError::params(format!("unknown parameter \"{field}\""))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_and_notifications_parse() {
        let request =
            parse_request(br#"{"jsonrpc":"2.0","id":7,"method":"a.b","params":{"x":1}}"#).unwrap();
        assert_eq!(request.id, Some(json!(7)));
        assert_eq!(request.method, "a.b");
        assert_eq!(request.params, json!({ "x": 1 }));
        let notification = parse_request(br#"{"jsonrpc":"2.0","method":"a"}"#).unwrap();
        assert_eq!(notification.id, None);
        assert_eq!(notification.params, json!({}));
    }

    #[test]
    fn malformed_messages_name_the_fault_and_keep_a_readable_id() {
        let code = |line: &[u8]| parse_request(line).unwrap_err();
        assert_eq!(code(b"nope").1.code, PARSE_ERROR);
        assert_eq!(code(b"[]").1.code, INVALID_REQUEST);
        let (id, error) = code(br#"{"id":"x","method":"a"}"#);
        assert_eq!((id, error.code), (json!("x"), INVALID_REQUEST));
        assert_eq!(
            code(br#"{"jsonrpc":"2.0","id":{},"method":"a"}"#).1.code,
            INVALID_REQUEST
        );
        assert_eq!(
            code(br#"{"jsonrpc":"2.0","id":1,"method":"a","params":[1]}"#)
                .1
                .code,
            INVALID_PARAMS
        );
    }

    #[test]
    fn only_the_same_major_protocol_is_served() {
        assert!(supports_protocol("1.0") && supports_protocol("1") && supports_protocol("1.9.2"));
        assert!(!supports_protocol("2.0") && !supports_protocol("") && !supports_protocol("1.x"));
    }

    #[test]
    fn error_kinds_travel_in_data() {
        let line = response_line(&json!(1), &Err(RpcError::refused("stale_node", "gone")));
        let value: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(value["error"]["data"]["kind"], "stale_node");
        assert!(line.ends_with('\n') && line.matches('\n').count() == 1);
    }
}
