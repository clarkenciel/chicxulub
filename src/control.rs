//! The control connection: one WebSocket carrying every method call and event.

use crate::proto::{
    self, ApiError, ClientInfo, EventMessage, Hello, Request, Response, ServerMessage, Welcome,
};
use crate::transport::{Socket, Transport};
use anyhow::{Context, Result, anyhow, bail};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;

pub struct ControlConnection {
    // `spawn` destructures these, so they stay crate-visible.
    socket: Socket,
    welcome: Welcome,
    next_id: u64,
    /// Events that arrived while waiting for a response.
    events: VecDeque<EventMessage>,
}

impl ControlConnection {
    /// Opens a connection and completes the hello/welcome handshake. Pass the
    /// `reconnect_token` from the last welcome to continue that client.
    pub async fn open(
        transport: &dyn Transport,
        client: ClientInfo,
        reconnect_token: Option<String>,
    ) -> Result<Self> {
        let mut socket = transport.open_control().await?;

        let hello = Hello {
            api_revision: proto::API_REVISION,
            api_min_revision: None,
            client,
            reconnect_token,
        };
        let hello = serde_json::to_string(&hello)?;
        if hello.len() >= proto::COMPRESSION_THRESHOLD {
            bail!(
                "hello is {} bytes, which must stay under {}",
                hello.len(),
                proto::COMPRESSION_THRESHOLD
            );
        }
        socket.send(Message::Text(hello.into())).await?;

        // The welcome is always the server's first message.
        let welcome = loop {
            let message = next_text(&mut socket)
                .await?
                .ok_or_else(|| anyhow!("connection closed before the welcome arrived"))?;
            match serde_json::from_str::<ServerMessage>(&message) {
                Ok(ServerMessage::Welcome(welcome)) => break welcome,
                Ok(ServerMessage::Unknown) => continue,
                Ok(other) => bail!("expected a welcome, got {other:?}"),
                Err(error) => bail!("parsing the welcome: {error}: {message}"),
            }
        };

        if welcome.protocol != proto::CONTROL_PROTOCOL {
            bail!(
                "server speaks {:?}, not {:?}",
                welcome.protocol,
                proto::CONTROL_PROTOCOL
            );
        }

        Ok(Self { socket, welcome, next_id: 1, events: VecDeque::new() })
    }

    pub fn welcome(&self) -> &Welcome {
        &self.welcome
    }

    /// Calls a method and waits for its response. Events that arrive first are
    /// queued, so none is lost.
    pub async fn call(&mut self, method: &str, payload: Value) -> Result<CallResult> {
        let id = self.next_id.to_string();
        self.next_id += 1;

        let request = Request { id: id.clone(), method: method.to_owned(), payload };
        let request = serde_json::to_string(&request)?;
        let limit = self.welcome.limits.max_message_bytes;
        if request.len() as u64 > limit {
            bail!("request to {method} is {} bytes, over the {limit} limit", request.len());
        }
        self.socket.send(Message::Text(request.into())).await?;

        loop {
            let message = next_text(&mut self.socket)
                .await?
                .ok_or_else(|| anyhow!("connection closed while waiting for {method}"))?;
            match serde_json::from_str::<ServerMessage>(&message) {
                Ok(ServerMessage::Response(response)) if response.id == id => {
                    return finish(method, response);
                }
                // A response to a request we are no longer waiting for.
                Ok(ServerMessage::Response(_)) => continue,
                Ok(ServerMessage::Event(event)) => self.events.push_back(event),
                Ok(ServerMessage::Welcome(_)) => bail!("a second welcome arrived"),
                Ok(ServerMessage::Unknown) => continue,
                Err(error) => bail!("parsing a server message: {error}: {message}"),
            }
        }
    }

    /// Calls a block method, which takes `session_id` and `block_id` beside its
    /// own arguments under `args`.
    pub async fn call_block(
        &mut self,
        method: &str,
        session_id: &str,
        block_id: &str,
        args: Value,
    ) -> Result<CallResult> {
        self.call(
            method,
            json!({ "session_id": session_id, "block_id": block_id, "args": args }),
        )
        .await
    }

    /// Events queued while waiting for responses, oldest first.
    pub fn take_events(&mut self) -> Vec<EventMessage> {
        self.events.drain(..).collect()
    }

    /// The next event, from the queue or from the connection.
    pub async fn next_event(&mut self) -> Result<Option<EventMessage>> {
        if let Some(event) = self.events.pop_front() {
            return Ok(Some(event));
        }
        loop {
            let Some(message) = next_text(&mut self.socket).await? else {
                return Ok(None);
            };
            match serde_json::from_str::<ServerMessage>(&message) {
                Ok(ServerMessage::Event(event)) => return Ok(Some(event)),
                Ok(_) => continue,
                Err(error) => bail!("parsing a server message: {error}: {message}"),
            }
        }
    }
}

/// A method's result, with the `seq` that says which events it already includes.
#[derive(Debug, Clone)]
pub struct CallResult {
    pub payload: Value,
    /// Skip events whose `seq` is at most this; the result already has them.
    pub seq: u64,
}

fn finish(method: &str, response: Response) -> Result<CallResult> {
    if let Some(error) = response.error {
        return Err(anyhow::Error::new(error).context(format!("{method} failed")));
    }
    Ok(CallResult {
        payload: response.payload.unwrap_or(Value::Null),
        seq: response.seq,
    })
}

/// Reads the next text message, answering pings and skipping everything else.
/// Returns `None` once the connection closes.
async fn next_text(socket: &mut Socket) -> Result<Option<String>> {
    loop {
        let Some(message) = socket.next().await else {
            return Ok(None);
        };
        match message.context("reading from the control connection")? {
            Message::Text(text) => return Ok(Some(text.to_string())),
            // tungstenite queues the pong itself; flushing sends it.
            Message::Ping(_) => socket.flush().await?,
            Message::Pong(_) | Message::Frame(_) => {}
            Message::Close(frame) => {
                // The close reason says what we did wrong, so keep it.
                return match frame {
                    Some(frame) => Err(anyhow!(
                        "server closed the control connection: {} ({})",
                        frame.reason,
                        frame.code
                    )),
                    None => Ok(None),
                };
            }
            // A binary message on the control connection is a protocol error.
            Message::Binary(_) => bail!("server sent a binary control message"),
        }
    }
}

/// Turns a failed call's error back into its `code`, for branching.
pub fn error_code(error: &anyhow::Error) -> Option<&str> {
    error.downcast_ref::<ApiError>().map(|error| error.code.as_str())
}

// ---------------------------------------------------------------------------
// The control task
// ---------------------------------------------------------------------------

/// A handle to the control task, cheap to clone.
///
/// Requests go through one channel, so they reach the server in the order they
/// were made. That matters because the server runs `client.key`,
/// `client.action`, `block.event` and the focus and layout methods one at a
/// time, in arrival order, and keys must not overtake each other.
#[derive(Debug, Clone)]
pub struct ControlClient {
    requests: mpsc::UnboundedSender<Outgoing>,
}

#[derive(Debug)]
struct Outgoing {
    method: String,
    payload: Value,
    reply: oneshot::Sender<Result<CallResult>>,
}

impl ControlClient {
    /// Calls a method and waits for its response.
    pub async fn call(&self, method: &str, payload: Value) -> Result<CallResult> {
        self.request(method, payload).await
    }

    /// Sends a request now, and returns the wait for its response.
    ///
    /// The request takes its place in line here, before anything is awaited,
    /// so a caller can leave the waiting to a task and still know that the
    /// next request follows this one.
    pub fn request(
        &self,
        method: &str,
        payload: Value,
    ) -> impl Future<Output = Result<CallResult>> + Send + use<> {
        let (reply, answer) = oneshot::channel();
        let sent = self.requests.send(Outgoing { method: method.to_owned(), payload, reply });
        async move {
            sent.map_err(|_| anyhow!("the control task has stopped"))?;
            answer.await.map_err(|_| anyhow!("the control task dropped the request"))?
        }
    }

    /// Calls a block's method by its short name, whoever makes the block.
    ///
    /// Every block with a terminal UI has the methods a terminal renderer
    /// needs (`resize`, `format`, `title` and so on), but a method's full
    /// name starts with its creator, and `com.superlogical.terminal.resize`
    /// is refused by a block of any other. `block.method` finds the method on
    /// the block itself. It does not wait in line with `client.key`.
    pub async fn call_method(
        &self,
        method: &str,
        session_id: &str,
        block_id: &str,
        args: Value,
    ) -> Result<CallResult> {
        self.call(
            "block.method",
            json!({
                "session_id": session_id,
                "block_id": block_id,
                "method": method,
                "args": args,
            }),
        )
        .await
    }

    /// Calls a block method, which takes `session_id` and `block_id` beside its
    /// own arguments under `args`.
    pub async fn call_block(
        &self,
        method: &str,
        session_id: &str,
        block_id: &str,
        args: Value,
    ) -> Result<CallResult> {
        self.call(
            method,
            json!({ "session_id": session_id, "block_id": block_id, "args": args }),
        )
        .await
    }
}

impl ControlConnection {
    /// Hands the connection to a task and returns a handle to it, plus the
    /// events the server sends.
    ///
    /// The task is the only thing that touches the socket, so calls and events
    /// no longer block each other: a client that stops reading would eventually
    /// fall 8 MiB of events behind and be disconnected.
    pub fn spawn(self) -> (ControlClient, mpsc::UnboundedReceiver<EventMessage>) {
        let (request_tx, mut request_rx) = mpsc::unbounded_channel::<Outgoing>();
        let (event_tx, event_rx) = mpsc::unbounded_channel::<EventMessage>();

        let ControlConnection { socket, welcome, mut next_id, events } = self;
        for queued in events {
            let _ = event_tx.send(queued);
        }
        let limit = welcome.limits.max_message_bytes;

        tokio::spawn(async move {
            let (mut sink, mut stream) = socket.split();
            let mut pending: HashMap<String, oneshot::Sender<Result<CallResult>>> =
                HashMap::new();

            loop {
                tokio::select! {
                    // Send a request. Taking these from one channel is what
                    // keeps them in order on the wire.
                    outgoing = request_rx.recv() => {
                        let Some(outgoing) = outgoing else { break };
                        let id = next_id.to_string();
                        next_id += 1;

                        let request = Request {
                            id: id.clone(),
                            method: outgoing.method.clone(),
                            payload: outgoing.payload,
                        };
                        let encoded = match serde_json::to_string(&request) {
                            Ok(encoded) => encoded,
                            Err(error) => {
                                let _ = outgoing.reply.send(Err(error.into()));
                                continue;
                            }
                        };
                        if encoded.len() as u64 > limit {
                            let _ = outgoing.reply.send(Err(anyhow!(
                                "request to {} is {} bytes, over the {limit} limit",
                                outgoing.method,
                                encoded.len()
                            )));
                            continue;
                        }
                        if let Err(error) = sink.send(Message::Text(encoded.into())).await {
                            let _ = outgoing.reply.send(Err(error.into()));
                            break;
                        }
                        pending.insert(id, outgoing.reply);
                    }

                    // Read whatever the server sent.
                    incoming = stream.next() => {
                        let Some(incoming) = incoming else { break };
                        let message = match incoming {
                            Ok(message) => message,
                            Err(error) => {
                                fail_all(&mut pending, &format!("control connection lost: {error}"));
                                break;
                            }
                        };
                        match message {
                            Message::Text(text) => {
                                match serde_json::from_str::<ServerMessage>(&text) {
                                    Ok(ServerMessage::Response(response)) => {
                                        if let Some(reply) = pending.remove(&response.id) {
                                            let _ = reply.send(finish(&response.id.clone(), response));
                                        }
                                    }
                                    Ok(ServerMessage::Event(event)) => {
                                        if event_tx.send(event).is_err() {
                                            break;
                                        }
                                    }
                                    // A second welcome, or a type we don't know.
                                    Ok(_) => {}
                                    Err(_) => {}
                                }
                            }
                            // tungstenite queues the pong; flushing sends it.
                            Message::Ping(_) => {
                                let _ = sink.flush().await;
                            }
                            Message::Close(frame) => {
                                let reason = frame
                                    .map(|frame| format!("{} ({})", frame.reason, frame.code))
                                    .unwrap_or_else(|| "no reason given".to_owned());
                                fail_all(
                                    &mut pending,
                                    &format!("server closed the control connection: {reason}"),
                                );
                                break;
                            }
                            _ => {}
                        }
                    }
                }
            }

            fail_all(&mut pending, "the control connection closed");
        });

        (ControlClient { requests: request_tx }, event_rx)
    }
}

fn fail_all(
    pending: &mut HashMap<String, oneshot::Sender<Result<CallResult>>>,
    reason: &str,
) {
    for (_, reply) in pending.drain() {
        let _ = reply.send(Err(anyhow!("{reason}")));
    }
}
