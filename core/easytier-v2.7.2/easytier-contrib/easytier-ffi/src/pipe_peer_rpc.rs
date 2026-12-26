//! VV Remote's pre-session candidate exchange. The shared node routes ordinary
//! EasyTier Peer RPC messages. It never hosts a VV service or decodes candidates.
use std::any::TypeId;
use std::sync::{Arc, Weak};
use std::time::Duration;

use bytes::Bytes;
use easytier_proto::rpc_types::{
    __rt::RpcClientFactory,
    controller::BaseController,
    descriptor::{MethodDescriptor, ServiceDescriptor},
    error::{Error, Result as RpcResult},
    handler::{Handler, HandlerExt},
};
use vibe_quic_core::peer_rendezvous::{PeerRendezvousHandler, RpcFuture};

use crate::pipe_endpoint::EasyTierRawPipe;

const TIMEOUT: Duration = Duration::from_millis(800);
const MAX_BYTES: usize = 1200;

// The signed candidate message is the RPC body. No second protobuf wrapper,
// address discovery service or change to EasyTier's wire format is needed.
#[derive(Clone, Default, Debug)]
struct Rendezvous;

#[derive(Clone, Copy, Debug)]
struct Exchange;

impl TryFrom<u8> for Exchange {
    type Error = ();
    fn try_from(index: u8) -> Result<Self, ()> {
        (index == 0).then_some(Exchange).ok_or(())
    }
}

impl MethodDescriptor for Exchange {
    fn name(&self) -> &'static str {
        "exchange"
    }
    fn proto_name(&self) -> &'static str {
        "Exchange"
    }
    fn input_type(&self) -> TypeId {
        TypeId::of::<Bytes>()
    }
    fn input_proto_type(&self) -> &'static str {
        "bytes"
    }
    fn output_type(&self) -> TypeId {
        TypeId::of::<Bytes>()
    }
    fn output_proto_type(&self) -> &'static str {
        "bytes"
    }
    fn index(&self) -> u8 {
        0
    }
}

impl ServiceDescriptor for Rendezvous {
    type Method = Exchange;
    fn name(&self) -> &'static str {
        "VvRendezvousV1"
    }
    fn proto_name(&self) -> &'static str {
        "VvRendezvousV1"
    }
    fn methods(&self) -> &'static [Exchange] {
        &[Exchange]
    }
}

impl RpcClientFactory for Rendezvous {
    type Descriptor = Self;
    type Controller = BaseController;
    type ClientImpl = Box<dyn HandlerExt<Controller = BaseController>>;

    fn new(
        handler: impl Handler<Descriptor = Self, Controller = BaseController>,
    ) -> Self::ClientImpl {
        Box::new(handler)
    }
}

fn check_route(local: u32, route: Option<(u32, u32)>) -> RpcResult<u32> {
    match route {
        Some((peer, destination))
            if destination == local && local != 0 && peer != 0 && peer != local =>
        {
            Ok(peer)
        }
        _ => Err(Error::DecodeError),
    }
}

fn check_size(payload: &[u8]) -> RpcResult<()> {
    (1..=MAX_BYTES)
        .contains(&payload.len())
        .then_some(())
        .ok_or(Error::DecodeError)
}

#[derive(Clone)]
struct Service {
    pipe: Weak<EasyTierRawPipe>,
    handler: Arc<dyn PeerRendezvousHandler>,
}

#[async_trait::async_trait]
impl Handler for Service {
    type Descriptor = Rendezvous;
    type Controller = BaseController;

    async fn call(&self, ctrl: BaseController, _: Exchange, input: Bytes) -> RpcResult<Bytes> {
        check_size(&input)?;
        let pipe = self
            .pipe
            .upgrade()
            .filter(|p| p.allows_physical_breakout())
            .ok_or(Error::Shutdown)?;
        // The transport route is not an identity. The signed handler binds both
        // peer IDs to paired keys before authorizing any work.
        let source = check_route(pipe.my_peer_id(), ctrl.peer_route)?;
        let reply = tokio::time::timeout(TIMEOUT, self.handler.handle(source, input.to_vec()))
            .await?
            .map_err(|_| Error::TunnelError("rendezvous rejected".into()))?;
        check_size(&reply)?;
        if !pipe.is_running() {
            return Err(Error::Shutdown);
        }
        Ok(reply.into())
    }
}

pub(crate) fn install(
    pipe: &Arc<EasyTierRawPipe>,
    handler: Arc<dyn PeerRendezvousHandler>,
) -> bool {
    if !pipe.allows_physical_breakout() || pipe.my_peer_id() == 0 {
        return false;
    }
    // Registration atomically replaces this service within the same domain.
    // The weak pipe avoids a cycle through the peer manager's service registry.
    pipe.peer_manager()
        .get_peer_rpc_mgr()
        .rpc_server()
        .registry()
        .register(
            Service {
                pipe: Arc::downgrade(pipe),
                handler,
            },
            pipe.network_name(),
        );
    true
}

pub(crate) fn exchange(pipe: Arc<EasyTierRawPipe>, peer: u32, request: Vec<u8>) -> RpcFuture {
    Box::pin(async move {
        let local = pipe.my_peer_id();
        if !pipe.allows_physical_breakout()
            || local == 0
            || peer == 0
            || peer == local
            || check_size(&request).is_err()
        {
            return Err("invalid peer rendezvous".into());
        }
        // Notify EasyTier's existing lazy P2P scheduler without sending data.
        let manager = pipe.peer_manager();
        manager.mark_recent_traffic(peer);
        let client = manager
            .get_peer_rpc_mgr()
            .rpc_client()
            .scoped_client::<Rendezvous>(local, peer, pipe.network_name().to_owned());
        let ctrl = BaseController {
            timeout_ms: TIMEOUT.as_millis() as i32,
            ..Default::default()
        };
        let reply = tokio::time::timeout(
            TIMEOUT,
            client.call_method(ctrl, Exchange.index(), request.into()),
        )
        .await
        .map_err(|_| "peer rendezvous timed out")?
        .map_err(|_| "peer rendezvous failed")?;
        if !pipe.is_running() || check_size(&reply).is_err() {
            return Err("invalid peer rendezvous response".into());
        }
        Ok(reply.to_vec())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requires_matching_peer_route_and_a_bounded_payload() {
        assert_eq!(check_route(2, Some((1, 2))).unwrap(), 1);
        for route in [None, Some((2, 2)), Some((0, 2)), Some((1, 3))] {
            assert!(check_route(2, route).is_err());
        }
        assert!(check_route(0, Some((1, 0))).is_err());
        assert!(check_size(&[]).is_err());
        assert!(check_size(&[0; MAX_BYTES]).is_ok());
        assert!(check_size(&[0; MAX_BYTES + 1]).is_err());
        assert!(Exchange::try_from(Exchange.index()).is_ok());
        assert!(Exchange::try_from(1u8).is_err());
    }
}
