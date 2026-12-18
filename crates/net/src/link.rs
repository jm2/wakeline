// SPDX-License-Identifier: GPL-3.0-or-later
//! The client's side of a connection. [`Link`] is the same whether the game
//! is hosted in this process ([`crate::server::LocalLink`]) or across the
//! network ([`RemoteLink`]).
//!
//! Over QUIC, inputs go twice: as a datagram, which can't be held up behind
//! a lost packet, and on the reliable stream, which can't be lost. Whichever
//! arrives first counts; the copy is recognised by its number. Clock pings
//! go as datagrams only, and are stamped the moment they arrive.

use std::net::SocketAddr;
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::Duration;

use proto::{ClientMsg, Deframer, SeatToken, ServerMsg};
use serde::de::DeserializeOwned;

use crate::tls::{self, Fingerprint};

#[derive(Clone, Debug)]
pub enum LinkEvent {
    /// The transport is up. For a remote host, `fingerprint` is its
    /// certificate's, to show (trust on first use) or remember.
    Connected {
        fingerprint: Option<Fingerprint>,
    },
    Msg(ServerMsg),
    /// A clock ping came back, received at `recv_us` (see [`crate::clock_us`]).
    Pong {
        sent_us: u64,
        host_us: u64,
        recv_us: u64,
    },
    /// The connection ended on purpose (refused, left, or the host ended
    /// the game), with a reason to show.
    Closed(String),
    /// The network lost the host: it stopped answering, or no longer knows
    /// the connection. Connecting again with the token from the welcome may
    /// get the player's rider back ([`reconnect`], ADR 0011).
    Lost(String),
}

pub trait Link: Send {
    fn send(&mut self, msg: ClientMsg);
    /// The next event, if any; never blocks.
    fn try_recv(&mut self) -> Option<LinkEvent>;
}

/// Read one length-prefixed message from a QUIC stream.
pub(crate) async fn read_msg<T: DeserializeOwned>(
    recv: &mut quinn::RecvStream,
    de: &mut Deframer,
) -> Result<T, String> {
    let mut buf = [0u8; 16 * 1024];
    loop {
        if let Some(f) = de.next_frame().map_err(|e| e.0)? {
            return proto::decode::<T>(&f).map_err(|e| e.0);
        }
        match recv.read(&mut buf).await.map_err(|e| e.to_string())? {
            Some(n) => de.push(&buf[..n]),
            None => return Err("stream closed".into()),
        }
    }
}

/// A connection to a host across the network.
pub struct RemoteLink {
    to_net: tokio::sync::mpsc::UnboundedSender<ClientMsg>,
    from_net: mpsc::Receiver<LinkEvent>,
    thread: Option<JoinHandle<()>>,
}

/// How a connection ended.
enum Ended {
    Closed(String),
    Lost(String),
}

/// A connection error: lost if the host stopped answering or no longer
/// knows the connection, otherwise closed on purpose.
fn ended(conn: &quinn::Connection, e: impl ToString) -> Ended {
    use quinn::ConnectionError as E;
    match conn.close_reason() {
        Some(E::TimedOut | E::Reset) => Ended::Lost(e.to_string()),
        _ => Ended::Closed(e.to_string()),
    }
}

/// Connect to a host. With `pinned`, only that certificate is accepted
/// (discovery joins); without it, the host's fingerprint is reported in
/// [`LinkEvent::Connected`] (manual joins). Progress and failures arrive as
/// events; this never blocks.
pub fn connect(addr: SocketAddr, pinned: Option<Fingerprint>, name: &str) -> RemoteLink {
    open(addr, pinned, name, None)
}

/// Connect again, after the connection to that host was lost, to the rider
/// that `token` holds.
pub fn reconnect(
    addr: SocketAddr,
    pinned: Fingerprint,
    name: &str,
    token: SeatToken,
) -> RemoteLink {
    open(addr, Some(pinned), name, Some(token))
}

fn open(
    addr: SocketAddr,
    pinned: Option<Fingerprint>,
    name: &str,
    resume: Option<SeatToken>,
) -> RemoteLink {
    let (to_net, mut outgoing) = tokio::sync::mpsc::unbounded_channel::<ClientMsg>();
    let (events, from_net) = mpsc::channel();
    // The host takes no more (and a hello must stay small).
    let name = proto::clean_text(name, proto::NAME_MOST);
    let thread = std::thread::Builder::new()
        .name("wakeline-link".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    let _ = events.send(LinkEvent::Closed(e.to_string()));
                    return;
                }
            };
            let ev = events.clone();
            let r = rt.block_on(async move {
                let closed = |e: String| Ended::Closed(e);
                let (cfg, seen) = tls::client_config(pinned).map_err(closed)?;
                let local: SocketAddr = if addr.is_ipv6() {
                    "[::]:0".parse().expect("addr")
                } else {
                    "0.0.0.0:0".parse().expect("addr")
                };
                let mut ep =
                    quinn::Endpoint::client(local).map_err(|e| closed(e.to_string()))?;
                ep.set_default_client_config(cfg);
                let connecting = ep
                    .connect(addr, "wakeline")
                    .map_err(|e| closed(e.to_string()))?;
                let conn = match tokio::time::timeout(Duration::from_secs(8), connecting).await {
                    Err(_) => return Err(Ended::Lost(format!("no answer from {addr}"))),
                    Ok(Err(
                        e @ (quinn::ConnectionError::TimedOut | quinn::ConnectionError::Reset),
                    )) => return Err(Ended::Lost(e.to_string())),
                    Ok(Err(e)) => return Err(closed(e.to_string())),
                    Ok(Ok(c)) => c,
                };
                let fp = *seen.lock().expect("fingerprint lock");
                let _ = ev.send(LinkEvent::Connected { fingerprint: fp });
                let lost = |e: String| ended(&conn, e);

                let (mut ctl_send, mut ctl_recv) =
                    conn.open_bi().await.map_err(|e| lost(e.to_string()))?;
                let hello = ClientMsg::Hello {
                    major: proto::PROTOCOL_MAJOR,
                    minor: proto::PROTOCOL_MINOR,
                    build: env!("CARGO_PKG_VERSION").to_string(),
                    name,
                    resume,
                };
                ctl_send
                    .write_all(&proto::frame(&hello))
                    .await
                    .map_err(|e| lost(e.to_string()))?;
                let mut de = Deframer::default();
                match read_msg::<ServerMsg>(&mut ctl_recv, &mut de)
                    .await
                    .map_err(lost)?
                {
                    m @ ServerMsg::Welcome { .. } => {
                        let _ = ev.send(LinkEvent::Msg(m));
                    }
                    ServerMsg::Refused { reason } => return Err(closed(reason)),
                    other => return Err(closed(format!("unexpected first message {other:?}"))),
                }
                let mut world = conn.accept_uni().await.map_err(|e| lost(e.to_string()))?;
                let mut wde = Deframer::default();
                loop {
                    tokio::select! {
                        biased;
                        d = conn.read_datagram() => {
                            let d = d.map_err(|e| lost(e.to_string()))?;
                            let recv_us = crate::clock_us();
                            match proto::decode::<ServerMsg>(&d) {
                                Ok(ServerMsg::Pong { sent_us, host_us }) => {
                                    let _ = ev.send(LinkEvent::Pong { sent_us, host_us, recv_us });
                                }
                                Ok(m) => {
                                    let _ = ev.send(LinkEvent::Msg(m));
                                }
                                Err(_) => {}
                            }
                        }
                        out = outgoing.recv() => {
                            let Some(msg) = out else { break };
                            let leaving = msg == ClientMsg::Leave;
                            match &msg {
                                ClientMsg::Ping { .. } => {
                                    let _ = conn.send_datagram(proto::encode(&msg).into());
                                    continue;
                                }
                                ClientMsg::Input(_) => {
                                    let _ = conn.send_datagram(proto::encode(&msg).into());
                                }
                                _ => {}
                            }
                            ctl_send.write_all(&proto::frame(&msg)).await.map_err(|e| lost(e.to_string()))?;
                            if leaving {
                                // Make sure the host has read it before the
                                // connection closes, or a deliberate leave
                                // reads as a dropped connection.
                                let _ = ctl_send.finish();
                                let _ = tokio::time::timeout(Duration::from_secs(1), ctl_send.stopped()).await;
                                break;
                            }
                        }
                        m = read_msg::<ServerMsg>(&mut world, &mut wde) => {
                            if ev.send(LinkEvent::Msg(m.map_err(lost)?)).is_err() {
                                break;
                            }
                        }
                    }
                }
                conn.close(0u32.into(), b"bye");
                ep.wait_idle().await;
                Ok::<(), Ended>(())
            });
            let _ = events.send(match r {
                Ok(()) => LinkEvent::Closed("disconnected".into()),
                Err(Ended::Closed(e)) => LinkEvent::Closed(e),
                Err(Ended::Lost(e)) => LinkEvent::Lost(e),
            });
        })
        .expect("spawn link thread");
    RemoteLink {
        to_net,
        from_net,
        thread: Some(thread),
    }
}

impl Link for RemoteLink {
    fn send(&mut self, msg: ClientMsg) {
        let _ = self.to_net.send(msg);
    }
    fn try_recv(&mut self) -> Option<LinkEvent> {
        self.from_net.try_recv().ok()
    }
}

impl Drop for RemoteLink {
    fn drop(&mut self) {
        // Say goodbye and let the thread finish on its own: a UI shouldn't
        // wait on a slow network to close a menu.
        let _ = self.to_net.send(ClientMsg::Leave);
        drop(self.thread.take());
    }
}
