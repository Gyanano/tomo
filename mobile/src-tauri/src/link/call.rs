//! Keep audio on the same pinned, mutually authenticated route as chat. Only the page bridge needs Base64.
use super::*;
use base64::engine::general_purpose::STANDARD;
use futures_util::{SinkExt, StreamExt};
use tokio::sync::{mpsc, Mutex as AsyncMutex};
use tokio_tungstenite::{
    tungstenite::{handshake::{client::generate_key, derive_accept_key}, protocol::Role, Message},
    WebSocketStream,
};

pub(super) struct Call {
    pub(super) computer: String,
    session: String,
    send: mpsc::Sender<Message>,
    receive: Arc<AsyncMutex<mpsc::Receiver<Value>>>,
}

impl Link {
    pub async fn dial(&self, computer: String, bot: String, session: String) -> Result<(), String> {
        let (send, mut outgoing) = mpsc::channel(8);
        let (incoming, receive) = mpsc::channel(32);
        // Reserve before connecting. Hanging up or replacing this call drops its sender.
        *lock(&self.call) = Some(Call {
            computer: computer.clone(), session, send, receive: Arc::new(AsyncMutex::new(receive)),
        });
        let key = generate_key();
        let response = self.send(&computer, CALL_LIMIT, |http, base| {
            http.get(format!("{base}/api/v1/voice/call")).query(&[("bot", &bot)])
                .header("connection", "Upgrade").header("upgrade", "websocket")
                .header("sec-websocket-version", "13").header("sec-websocket-key", &key)
        });
        let answer = tokio::select! {
            result = response => result?,
            _ = outgoing.recv() => return Err("ended".into()),
        };
        let accept = derive_accept_key(key.as_bytes());
        if answer.status().as_u16() != 101 || !answer.headers().get("sec-websocket-accept").is_some_and(|v| v == accept.as_str()) {
            return Err("refused".into());
        }
        let upgraded = answer.upgrade().await.map_err(|_| "lost")?;
        let mut ws = WebSocketStream::from_raw_socket(upgraded, Role::Client, None).await;
        tokio::spawn(async move {
            let mut waiting = false;
            let mut ping = tokio::time::interval(Duration::from_secs(15));
            loop {
                let send = tokio::select! {
                    next = outgoing.recv() => match next {
                        Some(msg) => msg,
                        None => break,
                    },
                    _ = ping.tick() => {
                        if waiting { break; }
                        waiting = true;
                        Message::Ping(Default::default())
                    },
                    next = ws.next() => {
                        waiting = false;
                        let data = match next {
                            Some(Ok(Message::Text(text))) => json!({"text": text.as_str()}),
                            Some(Ok(Message::Binary(pcm))) => json!({"audio": STANDARD.encode(pcm)}),
                            Some(Ok(Message::Pong(_) | Message::Ping(_))) => continue,
                            _ => break,
                        };
                        if !matches!(tokio::time::timeout(CALL_LIMIT, incoming.send(data)).await, Ok(Ok(()))) { break; }
                        continue;
                    }
                };
                if !matches!(tokio::time::timeout(CALL_LIMIT, ws.send(send)).await, Ok(Ok(()))) { break; }
            }
        });
        Ok(())
    }

    pub async fn listen(&self, session: &str) -> Result<Value, String> {
        let receive = lock(&self.call).as_ref().filter(|c| c.session == session).ok_or("ended")?.receive.clone();
        let mut queue = receive.lock().await;
        let mut frames = Vec::new();
        if queue.recv_many(&mut frames, 16).await == 0 { return Err("ended".into()); }
        Ok(Value::Array(frames))
    }

    pub fn speak(&self, session: &str, text: Option<String>, audio: Option<String>) -> Result<(), String> {
        let msg = match (text, audio) {
            (Some(text), None) => Message::Text(text.into()),
            (None, Some(audio)) => Message::Binary(STANDARD.decode(audio).map_err(|_| "unreadable")?.into()),
            _ => return Err("unreadable".into()),
        };
        let call = lock(&self.call);
        let call = call.as_ref().filter(|c| c.session == session).ok_or("ended")?;
        call.send.try_send(msg).map_err(|_| "lost".into())
    }

    pub fn hang_up(&self, session: &str) {
        lock(&self.call).take_if(|c| c.session == session);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn call_uses_the_paired_route_and_keeps_audio_and_controls_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let link = Link::open(dir.path(), true);
        let phone = link.identity().unwrap().print();
        let computer = tls::Identity::new().unwrap();
        let addr = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let route = Route { base: format!("https://{}", addr.local_addr().unwrap()), rank: 0 };
        lock(&link.book).computers.insert("pc".into(), Computer { print: computer.print(), card: Card::default() });
        lock(&link.seen).insert("pc".into(), Seen { route: Some(route), ..Seen::default() });
        let server = tokio::spawn(async move {
            let tcp = addr.accept().await.unwrap().0;
            let tls = tokio_rustls::TlsAcceptor::from(Arc::new(tls::server(&computer).unwrap())).accept(tcp).await.unwrap();
            assert_eq!(tls::print_of(&tls.get_ref().1.peer_certificates().unwrap()[0]), phone);
            let mut ws = tokio_tungstenite::accept_hdr_async(tls, |req: &tokio_tungstenite::tungstenite::handshake::server::Request, res| {
                assert_eq!(req.uri().to_string(), "/api/v1/voice/call?bot=a%26b");
                Ok(res)
            }).await.unwrap();
            for data in [Message::Text("interrupt".into()), Message::Binary(vec![0, 255, 128, 1].into())] {
                loop {
                    let msg = ws.next().await.unwrap().unwrap();
                    if msg.is_ping() { continue; }
                    assert_eq!(msg, data);
                    ws.send(msg).await.unwrap();
                    break;
                }
            }
        });
        link.dial("pc".into(), "a&b".into(), "now".into()).await.unwrap();
        link.hang_up("old");
        assert!(link.speak("old", Some("hang_up".into()), None).is_err());
        link.speak("now", Some("interrupt".into()), None).unwrap();
        link.speak("now", None, Some("AP+AAQ==".into())).unwrap();
        let mut frames = vec![];
        while frames.len() < 2 {
            let batch = tokio::time::timeout(CALL_LIMIT, link.listen("now")).await.unwrap().unwrap();
            frames.extend_from_slice(batch.as_array().unwrap());
        }
        assert_eq!(frames, [json!({"text":"interrupt"}), json!({"audio":"AP+AAQ=="})]);
        server.await.unwrap();
        link.hang_up("now");
        assert!(link.listen("now").await.is_err());
    }
}
