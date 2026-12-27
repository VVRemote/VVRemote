//! VV Remote's QUIC payloads are already protected end-to-end. Keep
//! the transport envelope out of the IP proxy and enforce the same
//! direct-only policy and accounting as other outgoing data.
use super::*;

impl PeerManagerCore {
    pub async fn send_msg_vsp_raw_bypass(
        &self,
        msg: ZCPacket,
        dst_peer_id: PeerId,
    ) -> Result<(), Error> {
        // The 2.7 UDP sink treats an invalid payload as a writer failure.
        // Reject only the offending probe before it can close that writer.
        if msg.tunnel_payload().len()
            > crate::socket::udp::MAX_UDP_SESSION_DATAGRAM_SIZE
                - crate::packet::UDP_TUNNEL_HEADER_SIZE
        {
            return Err(Error::RouteError(Some("oversized VSP datagram".into())));
        }
        let router = &self.outbound_packet_router;
        let policy = router.context.packet_policy();
        router.mark_recent_traffic_with_policy(dst_peer_id, policy);
        router.check_p2p_only_before_send(dst_peer_id, policy)?;
        let size = msg.buf_len() as u64;
        send_msg_internal(
            router.peers.as_ref(),
            &router.foreign_network_client,
            &router.relay_peer_map,
            Some(&router.traffic_metrics),
            msg,
            dst_peer_id,
            policy.p2p_only,
        )
        .await?;
        router.counters.self_tx_bytes.add(size);
        router.counters.self_tx_packets.inc();
        Ok(())
    }

    pub fn is_auth_vsp_frame(pkt: &ZCPacket) -> bool {
        let Some(hdr) = pkt.peer_manager_header() else {
            return false;
        };
        let payload = pkt.payload();
        hdr.packet_type == PacketType::Data as u8
            && !hdr.is_encrypted()
            && !hdr.is_compressed()
            && hdr.is_not_send_to_tun()
            && hdr.is_no_proxy()
            && payload.len() >= 25
            && payload[0..3] == [0x56, 0x53, 0x01]
            && (1..=253).contains(&payload[3])
    }

    /// SEC-R2-02: Symmetric verification for direct or multi-hop public shared cluster servers.
    /// Requires `!peers.has_peer(peer_id)` AND either direct `foreign_client.has_next_hop(peer_id)`
    /// or `(is_public_server && !peers.has_peer(gateway) && foreign_client.has_next_hop(gateway))`,
    /// blocking any same-mesh neighbor from forging `is_public_server` to induce plaintext downgrade!
    pub async fn is_verified_public_server_peer(
        peer_id: PeerId,
        peers: &PeerMap,
        foreign_client: &ForeignNetworkClient,
    ) -> bool {
        if peers.has_peer(peer_id) {
            return false;
        }
        if foreign_client.has_next_hop(peer_id) {
            return true;
        }
        let claimed_public = peers
            .get_route_peer_info(peer_id)
            .await
            .and_then(|x| x.feature_flag.map(|f| f.is_public_server))
            .unwrap_or(false);
        if !claimed_public {
            return false;
        }
        peers
            .get_gateway_peer_id(peer_id, NextHopPolicy::LeastHop)
            .await
            .is_some_and(|gw| !peers.has_peer(gw) && foreign_client.has_next_hop(gw))
    }

    /// SEC-R2-02: Async inbound RPC validator supporting both 1-hop and multi-hop verified public cluster servers.
    pub async fn is_verified_foreign_public_rpc(
        pkt: &ZCPacket,
        peers: &PeerMap,
        foreign_client: &ForeignNetworkClient,
    ) -> bool {
        let Some(hdr) = pkt.peer_manager_header() else {
            return false;
        };
        if (hdr.packet_type != PacketType::RpcReq as u8
            && hdr.packet_type != PacketType::RpcResp as u8)
            || hdr.is_encrypted()
            || hdr.is_compressed()
        {
            return false;
        }
        Self::is_verified_public_server_peer(hdr.from_peer_id.get(), peers, foreign_client).await
    }

    /// Synchronous 1-hop foreign bootstrap RPC validator retained for direct unit tests.
    #[inline]
    pub fn is_foreign_bootstrap_rpc(
        pkt: &ZCPacket,
        peers: &PeerMap,
        foreign_client: &ForeignNetworkClient,
    ) -> bool {
        let Some(hdr) = pkt.peer_manager_header() else {
            return false;
        };
        let from_peer_id = hdr.from_peer_id.get();
        (hdr.packet_type == PacketType::RpcReq as u8
            || hdr.packet_type == PacketType::RpcResp as u8)
            && !hdr.is_encrypted()
            && !hdr.is_compressed()
            && !peers.has_peer(from_peer_id)
            && foreign_client.has_next_hop(from_peer_id)
    }
}

impl PeerPacketRouter {
    pub(super) async fn allow_local_plaintext(
        &self,
        packet: &ZCPacket,
        ingress: PeerPacketIngress,
    ) -> bool {
        let Some(header) = packet.peer_manager_header() else {
            return false;
        };
        if header.is_compressed() {
            return false;
        }
        if PeerManagerCore::is_auth_vsp_frame(packet) {
            return true;
        }
        let sender = header.from_peer_id.get();
        if self.secure_mode_enabled {
            return packet.direct_session_verified
                || (sender == self.my_peer_id && ingress == PeerPacketIngress::Local);
        }
        if PeerManagerCore::is_verified_foreign_public_rpc(
            packet,
            &self.peers,
            &self.foreign_client,
        )
        .await
        {
            return true;
        }
        if ![
            PacketType::RpcReq as u8,
            PacketType::RpcResp as u8,
            PacketType::TaRpc as u8,
        ]
        .contains(&header.packet_type)
            || header.forward_counter > 2
        {
            return false;
        }
        let Some((peer, conn)) = ingress.peer_connection() else {
            return false;
        };
        if sender != peer
            || !self
                .peers
                .get_peer_by_id(peer)
                .is_some_and(|p| p.get_directly_connections().contains(&conn))
        {
            return false;
        }
        self.bootstrap_links
            .retain(|id, _| self.peers.has_peer(*id));
        self.bootstrap_links.insert(peer, conn);
        true
    }
}

impl PeerManagerCore {
    /// Install before starting connectors. Changes also reach existing links.
    pub fn set_vv_relay_permissions(&self, entries: &[(String, bool)]) {
        self.peer_connection_admission
            .relay_permissions
            .get_or_init(super::super::relay_permissions::Permissions::default)
            .set(entries);
    }

    /// Invalidates cached STUN NAT / public IPv6 observations and triggers fresh probing.
    pub fn invalidate_stun_info(&self) {
        self.context.update_stun_info();
    }
}
