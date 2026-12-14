//! What a request makes the kernel send back, as typed events.

use ferrumeditor_notebook::json::{Json, Object};
use ferrumeditor_notebook::{MimeBundle, Output};
use serde::Deserialize;
use serde_json::Value;

use crate::wire::Message;

/// The kernel's `execution_state`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionState {
    Starting,
    Busy,
    Idle,
    /// The kernel stopped answering or its channels closed.
    Dead,
}

impl ExecutionState {
    fn parse(state: &str) -> Option<Self> {
        match state {
            "starting" => Some(Self::Starting),
            "busy" => Some(Self::Busy),
            "idle" => Some(Self::Idle),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplyStatus {
    Ok,
    Error,
    Aborted,
}

/// A `*_reply` to a request.
#[derive(Debug, Clone, PartialEq)]
pub struct Reply {
    pub msg_type: String,
    pub status: ReplyStatus,
    /// `execute_reply` only.
    pub execution_count: Option<u64>,
    pub content: Value,
}

impl Reply {
    pub(crate) fn from_message(message: &Message) -> Self {
        let status = match message.content.get("status").and_then(Value::as_str) {
            Some("ok") => ReplyStatus::Ok,
            Some("aborted") => ReplyStatus::Aborted,
            _ => ReplyStatus::Error,
        };
        Self {
            msg_type: message.msg_type().to_string(),
            status,
            execution_count: message
                .content
                .get("execution_count")
                .and_then(Value::as_u64),
            content: message.content.clone(),
        }
    }
}

/// One thing a running request produced, in arrival order.
#[derive(Debug, Clone, PartialEq)]
pub enum KernelEvent {
    Status(ExecutionState),
    /// The kernel started running this code as `In [execution_count]`.
    ExecuteInput {
        execution_count: Option<u64>,
        code: String,
    },
    /// A stream, display, result or error output for the cell.
    /// `display_id` is set for displays that can be updated later.
    Output {
        output: Output,
        display_id: Option<String>,
    },
    UpdateDisplay {
        display_id: String,
        data: MimeBundle,
        metadata: Object,
    },
    ClearOutput {
        wait: bool,
    },
    /// The code asked for input (`input()`); answer with
    /// [`crate::KernelClient::input_reply`].
    InputRequest {
        prompt: String,
        password: bool,
    },
    Reply(Reply),
    /// Anything else with this request as parent (comm messages, …).
    Other(Box<Message>),
}

impl KernelEvent {
    /// The event for an IOPub or stdin message.
    pub(crate) fn from_message(message: &Message) -> Self {
        let content = &message.content;
        let display_id = || {
            content
                .pointer("/transient/display_id")
                .and_then(Value::as_str)
                .map(str::to_string)
        };
        match message.msg_type() {
            "status" => {
                let state = content.get("execution_state").and_then(Value::as_str);
                match state.and_then(ExecutionState::parse) {
                    Some(state) => Self::Status(state),
                    None => Self::Other(Box::new(message.clone())),
                }
            }
            "execute_input" => Self::ExecuteInput {
                execution_count: content.get("execution_count").and_then(Value::as_u64),
                code: content
                    .get("code")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
            },
            "clear_output" => Self::ClearOutput {
                wait: content
                    .get("wait")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            },
            "update_display_data" => match display_id() {
                Some(display_id) => Self::UpdateDisplay {
                    display_id,
                    data: MimeBundle::from_message(content.get("data")),
                    metadata: match content.get("metadata").map(Json::from) {
                        Some(Json::Object(o)) => o,
                        _ => Object::default(),
                    },
                },
                None => Self::Other(Box::new(message.clone())),
            },
            "input_request" => {
                #[derive(Deserialize)]
                struct InputRequest {
                    #[serde(default)]
                    prompt: String,
                    #[serde(default)]
                    password: bool,
                }
                match InputRequest::deserialize(content) {
                    Ok(r) => Self::InputRequest {
                        prompt: r.prompt,
                        password: r.password,
                    },
                    Err(_) => Self::Other(Box::new(message.clone())),
                }
            }
            msg_type => match Output::from_message(msg_type, content) {
                Some(output) => Self::Output {
                    output,
                    display_id: display_id(),
                },
                None => Self::Other(Box::new(message.clone())),
            },
        }
    }
}

/// `kernel_info_reply`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct KernelInfo {
    #[serde(default)]
    pub protocol_version: String,
    #[serde(default)]
    pub implementation: String,
    #[serde(default)]
    pub implementation_version: String,
    #[serde(default)]
    pub banner: String,
    pub language_info: LanguageInfo,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct LanguageInfo {
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub mimetype: String,
    #[serde(default)]
    pub file_extension: String,
    #[serde(default)]
    pub pygments_lexer: Option<String>,
    #[serde(default)]
    pub codemirror_mode: Option<Value>,
}
