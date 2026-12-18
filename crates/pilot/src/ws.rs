//! The WebSocket connection both network backends share.
//!
//! A backend supplies a [`Wire`]: where to connect, what to say first, and
//! how to turn [`Outgoing`] into provider JSON and provider JSON into
//! [`Event`]s. This module owns the socket: it connects, waits for setup to
//! be accepted, pumps both directions, reconnects once when an established
//! connection drops, and reports every failure as an event with the key
//! removed. The address is never logged or put in an error as it is: it may
//! carry the key.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::handshake::client::Request;
use tokio_tungstenite::tungstenite::http::header::{HeaderName, HeaderValue};
use tokio_tungstenite::tungstenite::{Error as WsError, Message};

use crate::backend::{BackendInfo, ChannelSession, Event, Outgoing};
use crate::redact::{redact, Secret};
use crate::tls;

/// How long opening the socket may take.
pub(crate) const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// How long the provider may take to accept the setup message.
pub(crate) const SETUP_TIMEOUT: Duration = Duration::from_secs(15);
/// A connection that stayed up this long earns a fresh reconnect.
const RETRY_RESET_AFTER: Duration = Duration::from_secs(60);
/// How much of a refusal's body is read at all.
const MAX_ERROR_BODY: usize = 4096;
/// How much of an error text is shown, after the keys were removed.
const MAX_ERROR_CHARS: usize = 300;

/// Where to connect. Holds the key (in the address or in a header), so it has
/// no `Debug` and is never printed.
pub(crate) struct WsTarget {
    pub url: String,
    pub headers: Vec<(&'static str, String)>,
}

/// What one server message turned into.
#[derive(Default)]
pub(crate) struct Decoded {
    pub events: Vec<Event>,
    /// Messages to send back at once (for example the session update that
    /// answers `session.created`).
    pub send: Vec<String>,
    /// Setup has been accepted: queued input may flow.
    pub ready: bool,
}

/// A provider's wire format.
pub(crate) trait Wire: Send + 'static {
    fn info(&self) -> BackendInfo;
    fn target(&self) -> WsTarget;
    fn secrets(&self) -> Vec<Secret>;
    /// Messages to send as soon as the socket is open.
    fn on_open(&mut self, reconnect: bool) -> Vec<String>;
    fn encode(&mut self, msg: &Outgoing) -> Vec<String>;
    fn decode(&mut self, text: &str) -> Decoded;
}

/// Start the connection task. Must be called inside a tokio runtime.
pub(crate) fn spawn<W: Wire>(wire: W) -> ChannelSession {
    let (session, out_rx, ev_tx) = ChannelSession::pair(wire.info());
    tokio::spawn(drive(wire, out_rx, ev_tx));
    session
}

enum Ended {
    /// We closed it, or nobody is listening any more.
    Closed,
    Lost {
        reason: String,
        was_ready: bool,
        up_for: Duration,
    },
}

fn lost(reason: impl Into<String>, was_ready: bool, opened: Option<Instant>) -> Ended {
    Ended::Lost {
        reason: reason.into(),
        was_ready,
        up_for: opened.map(|t| t.elapsed()).unwrap_or(Duration::ZERO),
    }
}

async fn drive<W: Wire>(
    mut wire: W,
    mut out_rx: mpsc::UnboundedReceiver<Outgoing>,
    ev_tx: mpsc::UnboundedSender<Event>,
) {
    tls::ensure_crypto_provider();
    let secrets = wire.secrets();
    let provider = wire.info().provider;
    let clean = move |text: &str| -> String {
        let refs: Vec<&Secret> = secrets.iter().collect();
        // Keys out first, then the cut: never the other way round.
        redact(text, &refs).chars().take(MAX_ERROR_CHARS).collect()
    };
    let mut backlog: VecDeque<Outgoing> = VecDeque::new();
    let mut retries_left = 1u8;
    let mut reconnecting = false;
    loop {
        match run_connection(
            &mut wire,
            &mut out_rx,
            &ev_tx,
            &mut backlog,
            reconnecting,
            &clean,
        )
        .await
        {
            Ended::Closed => {
                let _ = ev_tx.send(Event::Closed);
                return;
            }
            Ended::Lost {
                reason,
                was_ready,
                up_for,
            } => {
                let reason = clean(&reason);
                if was_ready && up_for >= RETRY_RESET_AFTER {
                    retries_left = 1;
                }
                if was_ready && retries_left > 0 {
                    retries_left -= 1;
                    reconnecting = true;
                    let _ = ev_tx.send(Event::Error(format!(
                        "{provider}: connection lost ({reason}); reconnecting once"
                    )));
                    continue;
                }
                let what = if was_ready || reconnecting {
                    "connection lost"
                } else {
                    "could not connect"
                };
                let _ = ev_tx.send(Event::Error(format!("{provider}: {what} ({reason})")));
                let _ = ev_tx.send(Event::Closed);
                return;
            }
        }
    }
}

fn build_request(target: &WsTarget) -> Result<Request, String> {
    let mut request = target
        .url
        .as_str()
        .into_client_request()
        .map_err(|e| format!("the address is not usable: {e}"))?;
    for (name, value) in &target.headers {
        let name = HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| "a header name is not usable".to_string())?;
        let mut value = HeaderValue::from_str(value)
            .map_err(|_| "the key holds characters a header cannot carry".to_string())?;
        value.set_sensitive(true);
        request.headers_mut().insert(name, value);
    }
    Ok(request)
}

/// A connection error as text. The caller redacts it: a URL error names the
/// address, and a provider's error body may echo the key.
fn connect_error_text(e: &WsError) -> String {
    match e {
        WsError::Http(response) => {
            let mut text = format!("HTTP {}", response.status());
            if let Some(body) = response.body() {
                // Not cut to its final length here: a cut could split a key
                // and leave a piece that no longer matches. The caller
                // redacts first and cuts afterwards.
                let body = String::from_utf8_lossy(&body[..body.len().min(MAX_ERROR_BODY)]);
                let body = body.trim();
                if !body.is_empty() {
                    text.push_str(": ");
                    text.push_str(body);
                }
            }
            text
        }
        other => other.to_string(),
    }
}

async fn run_connection<W: Wire>(
    wire: &mut W,
    out_rx: &mut mpsc::UnboundedReceiver<Outgoing>,
    ev_tx: &mpsc::UnboundedSender<Event>,
    backlog: &mut VecDeque<Outgoing>,
    reconnecting: bool,
    clean: &(dyn Fn(&str) -> String + Send + Sync),
) -> Ended {
    let request = match build_request(&wire.target()) {
        Ok(r) => r,
        Err(e) => return lost(e, false, None),
    };
    let ws = match tokio::time::timeout(CONNECT_TIMEOUT, tokio_tungstenite::connect_async(request))
        .await
    {
        Err(_) => return lost("connecting timed out", false, None),
        Ok(Err(e)) => return lost(connect_error_text(&e), false, None),
        Ok(Ok((ws, _response))) => ws,
    };
    let opened = Instant::now();
    let (mut sink, mut stream) = ws.split();
    let mut ready = false;

    for text in wire.on_open(reconnecting) {
        if let Err(e) = sink.send(Message::text(text)).await {
            return lost(e.to_string(), false, Some(opened));
        }
    }

    let setup_deadline = tokio::time::sleep(SETUP_TIMEOUT);
    tokio::pin!(setup_deadline);

    loop {
        tokio::select! {
            msg = out_rx.recv() => match msg {
                None | Some(Outgoing::Close) => {
                    let _ = sink.send(Message::Close(None)).await;
                    let _ = sink.close().await;
                    return Ended::Closed;
                }
                Some(m) => {
                    if !ready {
                        // Sound from the gap of a reconnect is stale by the
                        // time it could be sent, and so is where playback stopped.
                        let stale = reconnecting
                            && matches!(m, Outgoing::Audio(_) | Outgoing::PlaybackStopped { .. });
                        if !stale {
                            backlog.push_back(m);
                        }
                        continue;
                    }
                    for text in wire.encode(&m) {
                        if let Err(e) = sink.send(Message::text(text)).await {
                            return lost(e.to_string(), ready, Some(opened));
                        }
                    }
                }
            },
            frame = stream.next() => {
                let text = match frame {
                    None => return lost("the server closed the connection", ready, Some(opened)),
                    Some(Err(e)) => return lost(e.to_string(), ready, Some(opened)),
                    Some(Ok(Message::Text(t))) => Some(t.as_str().to_string()),
                    // Google sends its JSON in binary frames as well as text ones.
                    Some(Ok(Message::Binary(b))) => String::from_utf8(b.to_vec()).ok(),
                    Some(Ok(Message::Close(frame))) => {
                        let reason = match frame {
                            Some(f) => format!(
                                "closed by the server, code {}: {}",
                                u16::from(f.code),
                                f.reason.as_str().trim()
                            ),
                            None => "closed by the server".to_string(),
                        };
                        return lost(reason, ready, Some(opened));
                    }
                    Some(Ok(Message::Ping(_))) => {
                        // The reply was queued by the library; push it out.
                        let _ = sink.flush().await;
                        None
                    }
                    Some(Ok(_)) => None,
                };
                let Some(text) = text else { continue };
                let decoded = wire.decode(&text);
                for reply in decoded.send {
                    if let Err(e) = sink.send(Message::text(reply)).await {
                        return lost(e.to_string(), ready, Some(opened));
                    }
                }
                for event in decoded.events {
                    let event = match event {
                        Event::Error(text) => Event::Error(clean(&text)),
                        other => other,
                    };
                    if ev_tx.send(event).is_err() {
                        let _ = sink.close().await;
                        return Ended::Closed;
                    }
                }
                if decoded.ready && !ready {
                    ready = true;
                    let first = if reconnecting { Event::Reconnected } else { Event::Ready };
                    if ev_tx.send(first).is_err() {
                        let _ = sink.close().await;
                        return Ended::Closed;
                    }
                    while let Some(m) = backlog.pop_front() {
                        for text in wire.encode(&m) {
                            if let Err(e) = sink.send(Message::text(text)).await {
                                return lost(e.to_string(), ready, Some(opened));
                            }
                        }
                    }
                }
            },
            _ = &mut setup_deadline, if !ready => {
                return lost("setup was not accepted in time", false, Some(opened));
            }
        }
    }
}

/// 16-bit samples as little-endian bytes.
pub(crate) fn pcm_to_bytes(samples: &[i16]) -> Vec<u8> {
    let mut out = Vec::with_capacity(samples.len() * 2);
    for s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

/// Little-endian bytes as 16-bit samples. A trailing odd byte is dropped.
pub(crate) fn bytes_to_pcm(bytes: &[u8]) -> Vec<i16> {
    bytes
        .chunks_exact(2)
        .map(|b| i16::from_le_bytes([b[0], b[1]]))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pcm_round_trip_is_little_endian() {
        let samples = [0i16, 1, -1, 0x1234, i16::MIN, i16::MAX];
        let bytes = pcm_to_bytes(&samples);
        assert_eq!(&bytes[..8], &[0, 0, 1, 0, 0xFF, 0xFF, 0x34, 0x12]);
        assert_eq!(bytes_to_pcm(&bytes), samples);
        assert_eq!(bytes_to_pcm(&[1, 0, 7]), vec![1]);
    }

    #[test]
    fn a_bad_address_is_an_error_not_a_panic() {
        let t = WsTarget {
            url: "not a url".into(),
            headers: vec![],
        };
        assert!(build_request(&t).is_err());
        let t = WsTarget {
            url: "ws://127.0.0.1:9/x".into(),
            headers: vec![("Authorization", "Bearer line\nbreak".into())],
        };
        let err = build_request(&t).unwrap_err();
        assert!(!err.contains("line"), "{err}");
    }

    #[test]
    fn header_values_are_marked_sensitive() {
        let t = WsTarget {
            url: "ws://127.0.0.1:9/x".into(),
            headers: vec![("Authorization", "Bearer sk-THISMUSTNOTSHOW".into())],
        };
        let req = build_request(&t).unwrap();
        let shown = format!("{:?}", req.headers());
        assert!(!shown.contains("THISMUSTNOTSHOW"), "{shown}");
    }
}
