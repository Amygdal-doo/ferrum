//! The Jupyter wire protocol (version 5.3): messages as ZeroMQ frames,
//! signed with HMAC-SHA256 over the four JSON parts and checked in
//! constant time.
//!
//! Frames: `[identities…, "<IDS|MSG>", signature, header, parent_header,
//! metadata, content, buffers…]`.

use bytes::Bytes;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::Sha256;

pub const DELIMITER: &[u8] = b"<IDS|MSG>";
pub const PROTOCOL_VERSION: &str = "5.3";

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WireError {
    #[error("message has no <IDS|MSG> delimiter")]
    NoDelimiter,
    #[error("message has too few frames")]
    TooFewFrames,
    #[error("bad message signature")]
    BadSignature,
    #[error("signature scheme `{0}` is not supported")]
    UnsupportedScheme(String),
    #[error("bad message JSON: {0}")]
    Json(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Header {
    pub msg_id: String,
    #[serde(default)]
    pub session: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub date: String,
    pub msg_type: String,
    #[serde(default)]
    pub version: String,
    /// Fields from newer protocol versions (e.g. `subshell_id`).
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Header {
    pub fn new(msg_type: &str, session: &str, username: &str) -> Self {
        Self {
            msg_id: uuid::Uuid::new_v4().to_string(),
            session: session.to_string(),
            username: username.to_string(),
            date: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, true),
            msg_type: msg_type.to_string(),
            version: PROTOCOL_VERSION.to_string(),
            extra: Map::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    /// ROUTER routing frames (and the IOPub topic); sent back unchanged in
    /// a reply.
    pub identities: Vec<Bytes>,
    pub header: Header,
    pub parent_header: Option<Header>,
    pub metadata: Value,
    pub content: Value,
    pub buffers: Vec<Bytes>,
}

impl Message {
    pub fn new(msg_type: &str, content: Value, session: &str, username: &str) -> Self {
        Self {
            identities: Vec::new(),
            header: Header::new(msg_type, session, username),
            parent_header: None,
            metadata: Value::Object(Map::new()),
            content,
            buffers: Vec::new(),
        }
    }

    /// A message answering or caused by `parent`, from the same session.
    pub fn child_of(parent: &Message, msg_type: &str, content: Value, session: &str) -> Self {
        let mut message = Self::new(msg_type, content, session, &parent.header.username);
        message.parent_header = Some(parent.header.clone());
        message.identities = parent.identities.clone();
        message
    }

    pub fn msg_type(&self) -> &str {
        &self.header.msg_type
    }

    pub fn msg_id(&self) -> &str {
        &self.header.msg_id
    }

    pub fn parent_msg_id(&self) -> Option<&str> {
        self.parent_header.as_ref().map(|h| h.msg_id.as_str())
    }

    pub fn to_frames(&self, signer: &Signer) -> Result<Vec<Bytes>, WireError> {
        let json = |v: &Value| serde_json::to_vec(v).map_err(|e| WireError::Json(e.to_string()));
        let header =
            serde_json::to_vec(&self.header).map_err(|e| WireError::Json(e.to_string()))?;
        let parent = match &self.parent_header {
            Some(h) => serde_json::to_vec(h).map_err(|e| WireError::Json(e.to_string()))?,
            None => b"{}".to_vec(),
        };
        let metadata = json(&self.metadata)?;
        let content = json(&self.content)?;
        let signature = signer.sign(&[&header, &parent, &metadata, &content]);

        let mut frames = self.identities.clone();
        frames.push(Bytes::from_static(DELIMITER));
        frames.push(Bytes::from(signature));
        frames.extend([header, parent, metadata, content].map(Bytes::from));
        frames.extend(self.buffers.iter().cloned());
        Ok(frames)
    }

    /// Parses and verifies frames; a bad signature is an error.
    pub fn from_frames(frames: Vec<Bytes>, signer: &Signer) -> Result<Self, WireError> {
        let split = frames
            .iter()
            .position(|f| f.as_ref() == DELIMITER)
            .ok_or(WireError::NoDelimiter)?;
        if frames.len() < split + 6 {
            return Err(WireError::TooFewFrames);
        }
        let parts = &frames[split + 2..split + 6];
        if !signer.verify(
            &frames[split + 1],
            [&parts[0], &parts[1], &parts[2], &parts[3]].map(|p| p.as_ref()),
        ) {
            return Err(WireError::BadSignature);
        }
        let parse = |bytes: &[u8]| -> Result<Value, WireError> {
            serde_json::from_slice(bytes).map_err(|e| WireError::Json(e.to_string()))
        };
        let header: Header =
            serde_json::from_slice(&parts[0]).map_err(|e| WireError::Json(e.to_string()))?;
        let parent = parse(&parts[1])?;
        let parent_header = match &parent {
            Value::Object(map) if map.is_empty() => None,
            _ => Some(serde_json::from_value(parent).map_err(|e| WireError::Json(e.to_string()))?),
        };
        Ok(Self {
            identities: frames[..split].to_vec(),
            header,
            parent_header,
            metadata: parse(&parts[2])?,
            content: parse(&parts[3])?,
            buffers: frames[split + 6..].to_vec(),
        })
    }
}

/// Signs and checks messages with a connection's key. An empty key means
/// messages are not signed (the signature frame is empty).
#[derive(Clone)]
pub struct Signer {
    key: Option<Vec<u8>>,
}

impl std::fmt::Debug for Signer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Signer")
            .field("signed", &self.key.is_some())
            .finish()
    }
}

impl Signer {
    pub fn new(scheme: &str, key: &str) -> Result<Self, WireError> {
        if key.is_empty() {
            return Ok(Self { key: None });
        }
        if scheme != "hmac-sha256" {
            return Err(WireError::UnsupportedScheme(scheme.to_string()));
        }
        Ok(Self {
            key: Some(key.as_bytes().to_vec()),
        })
    }

    fn mac(&self, key: &[u8], parts: &[&[u8]]) -> Hmac<Sha256> {
        // HMAC takes keys of any length.
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key)
            .unwrap_or_else(|_| unreachable!("HMAC accepts any key length"));
        for part in parts {
            mac.update(part);
        }
        mac
    }

    /// The hex signature of the four JSON parts.
    pub fn sign(&self, parts: &[&[u8]]) -> Vec<u8> {
        match &self.key {
            None => Vec::new(),
            Some(key) => hex(&self.mac(key, parts).finalize().into_bytes()).into_bytes(),
        }
    }

    /// Whether `signature` (hex) is right for the parts, compared in
    /// constant time.
    pub fn verify(&self, signature: &[u8], parts: [&[u8]; 4]) -> bool {
        let Some(key) = &self.key else {
            return true;
        };
        let Some(expected) = unhex(signature) else {
            return false;
        };
        self.mac(key, &parts).verify_slice(&expected).is_ok()
    }
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(DIGITS[(b >> 4) as usize] as char);
        out.push(DIGITS[(b & 15) as usize] as char);
    }
    out
}

fn unhex(text: &[u8]) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    let digit = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    text.chunks(2)
        .map(|pair| Some(digit(pair[0])? << 4 | digit(pair[1])?))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn signs_like_jupyter_client() {
        // HMAC-SHA256("key", "{}{}{}{}"), as jupyter_client computes it.
        let signer = Signer::new("hmac-sha256", "key").expect("signer");
        let signature = signer.sign(&[b"{}", b"{}", b"{}", b"{}"]);
        assert_eq!(
            signature,
            b"ca767b02c5bc061ed184a9a029e7f93a7f2f7ed4e8fe74120fc1212f0b008fa3"
        );
        assert!(signer.verify(&signature, [b"{}", b"{}", b"{}", b"{}"]));
        assert!(!signer.verify(&signature, [b"{}", b"{}", b"{}", b"{ }"]));
        assert!(!signer.verify(b"zz", [b"{}", b"{}", b"{}", b"{}"]));
    }

    #[test]
    fn frames_round_trip_and_reject_tampering() {
        let signer = Signer::new("hmac-sha256", "secret").expect("signer");
        let request = Message::new("execute_request", json!({"code": "1"}), "s", "me");
        let mut reply = Message::child_of(&request, "execute_reply", json!({"status": "ok"}), "k");
        reply.identities = vec![Bytes::from_static(b"peer")];
        let frames = reply.to_frames(&signer).expect("frames");
        assert_eq!(frames[0].as_ref(), b"peer");
        let back = Message::from_frames(frames.clone(), &signer).expect("verifies");
        assert_eq!(back, reply);
        assert_eq!(back.parent_msg_id(), Some(request.msg_id()));

        let mut tampered = frames.clone();
        tampered[6] = Bytes::from_static(br#"{"status":"error"}"#);
        assert_eq!(
            Message::from_frames(tampered, &signer),
            Err(WireError::BadSignature)
        );
        let other = Signer::new("hmac-sha256", "other").expect("signer");
        assert_eq!(
            Message::from_frames(frames, &other),
            Err(WireError::BadSignature)
        );
    }

    #[test]
    fn unsigned_and_unsupported_schemes() {
        let unsigned = Signer::new("hmac-sha256", "").expect("signer");
        assert!(unsigned.sign(&[b"x"]).is_empty());
        assert!(matches!(
            Signer::new("hmac-md5", "k"),
            Err(WireError::UnsupportedScheme(_))
        ));
    }
}
