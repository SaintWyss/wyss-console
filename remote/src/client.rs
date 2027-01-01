//! The phone's side.
use crate::{LINK, MAX_ANSWER, NOT_LINKED, PAIR, hex};
use iroh::{Endpoint, EndpointAddr, EndpointId, endpoint::{Connection, ConnectionError, VarInt}};
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Arc, time::Duration};
use tokio::{sync::Mutex, time::timeout};

pub struct Client {
    endpoint: Endpoint,
    /// One lock per computer: waiting for one that is off does not hold up the others.
    links: Mutex<HashMap<EndpointId, Arc<Mutex<Option<Connection>>>>>,
}

fn error(code: &str) -> Value {
    json!({"err": {"code": code}})
}

/// `sent` tells a request that may have reached the computer from one that did not.
async fn ask(c: &Connection, body: &[u8], wait: Duration) -> Result<Value, (bool, bool)> {
    let refused = || matches!(c.close_reason(), Some(ConnectionError::ApplicationClosed(f)) if f.error_code == VarInt::from_u32(NOT_LINKED));
    let Ok((mut send, mut recv)) = c.open_bi().await else { return Err((false, refused())) };
    let answer = timeout(wait, async {
        send.write_all(body).await.ok()?;
        send.finish().ok()?;
        serde_json::from_slice(&recv.read_to_end(MAX_ANSWER + 1024).await.ok()?).ok()
    });
    match answer.await {
        Ok(Some(value)) => Ok(value),
        _ => Err((true, refused())),
    }
}

impl Client {
    pub fn new(endpoint: Endpoint) -> Self {
        Self { endpoint, links: Mutex::default() }
    }

    /// Waits until the person at the computer accepts or the code expires.
    pub async fn pair(&self, to: impl Into<EndpointAddr>, secret: &[u8], name: &str) -> Value {
        let to = to.into();
        let id = to.id;
        let Ok(Ok(c)) = timeout(Duration::from_secs(20), self.endpoint.connect(to, PAIR)).await else {
            return error("unreachable");
        };
        let body = json!({"secret": hex(secret), "name": name}).to_string();
        let answer = ask(&c, body.as_bytes(), Duration::from_secs(crate::CODE_SECONDS + 10)).await;
        c.close(0u32.into(), b"done");
        match answer {
            Ok(mut value) => {
                if let Some(ok) = value.get_mut("ok").and_then(Value::as_object_mut) {
                    ok.insert("id".into(), json!(id.to_string()));
                    value
                } else if value["err"].is_object() {
                    value
                } else {
                    // Not trusted yet: any JSON can come back.
                    error("code_refused")
                }
            }
            Err(_) => error("code_refused"),
        }
    }

    /// One request. It is sent once: a write whose answer was lost is never repeated.
    pub async fn call(&self, to: impl Into<EndpointAddr>, op: &str, params: Value) -> Value {
        let to = to.into();
        // These answer when something happens at the computer, or is done there.
        let wait = Duration::from_secs(match op { "watch" => 270, "launch" => 330, "voice" => 170, _ => 15 });
        let body = json!({"op": op, "params": params}).to_string();
        let link = {
            let slot = self.links.lock().await.entry(to.id).or_default().clone();
            let mut slot = slot.lock().await;
            match slot.as_ref().filter(|c| c.close_reason().is_none()) {
                Some(c) => c.clone(),
                None => match timeout(Duration::from_secs(20), self.endpoint.connect(to.clone(), LINK)).await {
                    Ok(Ok(c)) => {
                        *slot = Some(c.clone());
                        c
                    }
                    _ => return error("unreachable"),
                },
            }
        };
        match ask(&link, body.as_bytes(), wait).await {
            Ok(value) => value,
            Err((_, true)) => error("not_linked"),
            Err((sent, _)) => {
                // A silent path stays open for a while: the next call starts with a new one.
                link.close(0u32.into(), b"stale");
                error(if sent { "outcome_unknown" } else { "unreachable" })
            }
        }
    }

    /// `direct`, `relay` or nothing when there is no connection.
    pub async fn path(&self, id: EndpointId) -> Option<(&'static str, u64)> {
        let slot = self.links.lock().await.get(&id)?.clone();
        let slot = slot.lock().await;
        let c = slot.as_ref().filter(|c| c.close_reason().is_none())?;
        c.paths().iter().find(|p| p.is_selected())
            .map(|p| (if p.is_relay() { "relay" } else { "direct" }, p.rtt().as_millis() as u64))
    }

    pub async fn close(&self) {
        // Closes every connection, and any still being made.
        self.endpoint.close().await;
    }
}
