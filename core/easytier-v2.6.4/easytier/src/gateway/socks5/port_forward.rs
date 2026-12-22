use super::*;

impl Socks5Server {
    async fn handle_port_forward_connection(
        mut incoming_socket: tokio::net::TcpStream,
        connector: Box<dyn AsyncTcpConnector<S = SocksTcpStream> + Send>,
        dst_addr: SocketAddr,
    ) {
        let outgoing_socket = match connector.tcp_connect(dst_addr, 10).await {
            Ok(socket) => socket,
            Err(e) => {
                tracing::error!("port forward: failed to connect to destination: {:?}", e);
                return;
            }
        };

        let mut outgoing_socket = outgoing_socket;
        match tokio::io::copy_bidirectional(&mut incoming_socket, &mut outgoing_socket).await {
            Ok((from_client, from_server)) => {
                tracing::info!(
                    "port forward connection finished: client->server: {} bytes, server->client: {} bytes",
                    from_client,
                    from_server
                );
            }
            Err(e) => {
                tracing::error!("port forward connection error: {:?}", e);
            }
        }
    }

    pub async fn add_port_forward(&self, cfg: PortForwardConfig) -> Result<(), Error> {
        match cfg.proto.to_lowercase().as_str() {
            "tcp" => {
                self.add_tcp_port_forward(&cfg).await?;
            }
            "udp" => {
                self.add_udp_port_forward(&cfg).await?;
            }
            _ => {
                return Err(anyhow::anyhow!(
                    "unsupported protocol: {}, only support udp / tcp",
                    cfg.proto
                )
                .into());
            }
        }
        self.global_ctx
            .issue_event(GlobalCtxEvent::PortForwardAdded(cfg.clone().into()));
        Ok(())
    }

    pub fn remove_port_forward(&self, cfg: PortForwardConfig) {
        let _ = self.cancel_tokens.remove(&cfg);
    }

    pub async fn add_tcp_port_forward(&self, cfg: &PortForwardConfig) -> Result<(), Error> {
        let (bind_addr, dst_addr) = (cfg.bind_addr, cfg.dst_addr);
        let listener = bind::<TcpListener>()
            .addr(bind_addr)
            .net_ns(self.global_ctx.net_ns.clone())
            .call()?;

        let net = self.net.clone();
        let entries = self.entries.clone();
        let entry_count = self.entry_count.clone();
        let tasks = Arc::new(std::sync::Mutex::new(JoinSet::new()));
        join_joinset_background(tasks.clone(), "tcp port forward".to_string());
        let forward_tasks = tasks;
        #[cfg(feature = "kcp")]
        let kcp_endpoint = self.kcp_endpoint.lock().await.clone();
        let peer_mgr = self.peer_manager.clone();
        let global_ctx = self.global_ctx.clone();
        let _endpoint_guard = global_ctx.register_gateway_endpoint(false, bind_addr);
        let cancel_token = CancellationToken::new();
        self.cancel_tokens
            .insert(cfg.clone(), cancel_token.clone().drop_guard());

        self.tasks.lock().unwrap().spawn(async move {
            let _keep_guard = _endpoint_guard;
            loop {
                let (incoming_socket, addr) = select! {
                    biased;
                    _ = cancel_token.cancelled() => {
                        tracing::info!("port forward for {:?} cancelled", bind_addr);
                        break;
                    }
                    res = listener.accept() => {
                        match res {
                            Ok(result) => result,
                            Err(err) => {
                                tracing::error!("port forward accept error = {:?}", err);
                                continue;
                            }
                        }
                    }
                };

                tracing::info!(
                    "port forward: accept new connection from {:?} to {:?}",
                    bind_addr,
                    dst_addr
                );

                let connector = Socks5AutoConnector {
                    #[cfg(feature = "kcp")]
                    kcp_endpoint: kcp_endpoint.clone(),
                    peer_mgr: peer_mgr.clone(),
                    entries: entries.clone(),
                    smoltcp_net: net.lock().await.as_ref().map(|net| net.smoltcp_net.clone()),
                    src_addr: addr,
                    global_ctx: global_ctx.clone(),
                    entry_count: entry_count.clone(),
                    inner_connector: parking_lot::Mutex::new(None),
                };

                forward_tasks
                    .lock()
                    .unwrap()
                    .spawn(Self::handle_port_forward_connection(
                        incoming_socket,
                        Box::new(connector),
                        dst_addr,
                    ));
            }
        });

        Ok(())
    }

    #[tracing::instrument(name = "add_udp_port_forward", skip(self))]
    pub async fn add_udp_port_forward(&self, cfg: &PortForwardConfig) -> Result<(), Error> {
        let (bind_addr, dst_addr) = (cfg.bind_addr, cfg.dst_addr);
        let socket = Arc::new(
            bind::<UdpSocket>()
                .addr(bind_addr)
                .net_ns(self.global_ctx.net_ns.clone())
                .call()?,
        );

        let entries = self.entries.clone();
        let entry_count = self.entry_count.clone();
        let net_ns = self.global_ctx.net_ns.clone();
        let net = self.net.clone();
        let udp_client_map = self.udp_client_map.clone();
        let udp_forward_task = self.udp_forward_task.clone();
        let global_ctx = self.global_ctx.clone();
        let _endpoint_guard = global_ctx.register_gateway_endpoint(true, bind_addr);
        let cancel_token = CancellationToken::new();
        let cleanup_cancel = cancel_token.clone();
        self.cancel_tokens
            .insert(cfg.clone(), cancel_token.clone().drop_guard());

        self.tasks.lock().unwrap().spawn(async move {
            let _keep_guard = _endpoint_guard;
            // Hoisted out of hot UDP recv loop to avoid 8 KiB heap allocation + zero-fill per packet:
            let mut buf = vec![0u8; 8192];
            loop {
                let (len, addr) = select! {
                    biased;
                    _ = cancel_token.cancelled() => {
                        tracing::info!("udp port forward for {:?} cancelled", bind_addr);
                        break;
                    }
                    res = socket.recv_from(&mut buf) => {
                        match res {
                            Ok(result) => result,
                            Err(err) => {
                                tracing::error!("udp port forward recv error = {:?}", err);
                                continue;
                            }
                        }
                    }
                };

                tracing::trace!(
                    "udp port forward recv packet from {:?}, len = {}",
                    addr,
                    len
                );

                let canon_dst_ip = match dst_addr.ip() {
                    IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(IpAddr::V6(v6)),
                    ip => ip,
                };
                let local_vip_opt = net.lock().await.as_ref().map(|n| IpAddr::V4(n.ipv4_addr.address()));
                if global_ctx.no_tun() && local_vip_opt == Some(canon_dst_ip) {
                    tracing::warn!("Blocked self-VIP UDP port_forward in no_tun mode to {:?}", dst_addr);
                    continue;
                }
                let effective_dst = if local_vip_opt == Some(canon_dst_ip) {
                    SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), dst_addr.port())
                } else {
                    SocketAddr::new(canon_dst_ip, dst_addr.port())
                };
                if dst_addr.port() == 0
                    || effective_dst.ip().is_unspecified()
                    || effective_dst.ip().is_multicast()
                    || global_ctx.is_local_gateway_target(true, &effective_dst)
                {
                    tracing::warn!("Blocked self-loopback UDP port_forward to {:?}", dst_addr);
                    continue;
                }

                let udp_client_key = UdpClientKey {
                    client_addr: addr,
                    dst_addr,
                };

                let binded_socket = udp_client_map.get(&udp_client_key);
                let client_info = match binded_socket {
                    Some(s) => s.clone(),
                    None => {
                        let _g = net_ns.guard();
                        // reserve a port so os will not use it to connect to the virtual network
                        let Ok(binded_socket) = tokio::net::UdpSocket::bind("0.0.0.0:0").await else {
                            tracing::error!("udp port forward ephemeral bind failed");
                            continue;
                        };
                        let Ok(mut local_addr) = binded_socket.local_addr() else {
                            continue;
                        };
                        let Some(cur_ipv4) = net.lock().await.as_ref().map(|net| net.ipv4_addr) else {
                            continue;
                        };
                        local_addr.set_ip(cur_ipv4.address().into());

                        let entry_key = Socks5Entry {
                            src: local_addr,
                            dst: dst_addr,
                            entry_type: UDP_ENTRY,
                        };

                        tracing::debug!("udp port forward binded socket = {:?}, entry_key = {:?}", local_addr, entry_key);

                        let client_info = Arc::new(UdpClientInfo {
                            client_addr: addr,
                            port_holder_socket: Arc::new(binded_socket),
                            local_addr,
                            last_active: AtomicCell::new(Instant::now()),
                            entries: entries.clone(),
                            entry_key,
                        });
                        udp_client_map.insert(udp_client_key.clone(), client_info.clone());
                        client_info
                    }
                };

                client_info.last_active.store(Instant::now());

                let entry_data = match entries.get(&client_info.entry_key) {
                    Some(data) => data,
                    None => {
                        let guard = net.lock().await;
                        let Some(net) = guard.as_ref() else {
                            continue;
                        };
                        let local_addr = net.ipv4_addr;
                        let sokcs_udp = if dst_addr.ip() == local_addr.address() {
                            SocksUdpSocket::UdpSocket(client_info.port_holder_socket.clone())
                        } else {
                            tracing::debug!("udp port forward bind new smol udp socket, {:?}", local_addr);
                            let Ok(smol_sock) = net
                                .smoltcp_net
                                .udp_bind(SocketAddr::new(
                                    IpAddr::V4(local_addr.address()),
                                    client_info.local_addr.port(),
                                ))
                                .await
                            else {
                                continue;
                            };
                            SocksUdpSocket::SmolUdpSocket(smol_sock)
                        };
                        let socks_udp = Arc::new(sokcs_udp);
                        entries.insert(
                            client_info.entry_key.clone(),
                            Socks5EntryData::Udp((socks_udp.clone(), udp_client_key.clone())),
                        );
                        entry_count.fetch_add(1, Ordering::Relaxed);

                        let socks = socket.clone();
                        let client_addr = addr;
                        let child_cancel = cancel_token.clone();
                        udp_forward_task.insert(
                            udp_client_key.clone(),
                            AbortOnDropHandle::new(tokio::spawn(async move {
                                let mut buf = vec![0u8; 8192];
                                loop {
                                    select! {
                                        biased;
                                        _ = child_cancel.cancelled() => {
                                            break;
                                        }
                                        res = socks_udp.recv_from(&mut buf) => {
                                            match res {
                                                Ok((len, dst_addr)) => {
                                                    tracing::trace!(
                                                        "udp port forward recv response packet from {:?}, len = {}, client_addr = {:?}",
                                                        dst_addr,
                                                        len,
                                                        client_addr
                                                    );
                                                    if let Err(e) = socks.send_to(&buf[..len], client_addr).await {
                                                        tracing::error!("udp forward send error = {:?}", e);
                                                    }
                                                }
                                                Err(e) => {
                                                    tracing::error!("udp forward recv error = {:?}", e);
                                                }
                                            }
                                        }
                                    }
                                }
                            })),
                        );

                        let Some(entry_ref) = entries.get(&client_info.entry_key) else {
                            continue;
                        };
                        entry_ref
                    }
                };

                let Socks5EntryData::Udp((s, _)) = entry_data.value() else {
                    tracing::warn!("unexpected non-udp entry in udp port forward map");
                    continue;
                };
                let s = s.clone();
                drop(entry_data);

                if let Err(e) = s.send_to(&buf[..len], dst_addr).await {
                    tracing::error!(?dst_addr, ?len, "udp port forward send error = {:?}", e);
                } else {
                    tracing::trace!(?dst_addr, ?len, "udp port forward send packet success");
                }
            }
        });

        // clean up task (exits cleanly when port forward rule is cancelled)
        let udp_client_map = self.udp_client_map.clone();
        let udp_forward_task = self.udp_forward_task.clone();
        let entries = self.entries.clone();
        let entry_count = self.entry_count.clone();
        let cancel_tokens = self.cancel_tokens.clone();
        self.tasks.lock().unwrap().spawn(async move {
            loop {
                select! {
                    biased;
                    _ = cleanup_cancel.cancelled() => {
                        udp_client_map.retain(|k, _| k.dst_addr != dst_addr);
                        udp_forward_task.retain(|k, _| udp_client_map.contains_key(k));
                        break;
                    }
                    _ = tokio::time::sleep(Duration::from_secs(30)) => {}
                }
                let now = Instant::now();
                udp_client_map.retain(|_, client_info| {
                    now.duration_since(client_info.last_active.load()).as_secs() < 600
                });
                udp_forward_task.retain(|k, _| udp_client_map.contains_key(k));
                entries.retain(|_, data| match data {
                    Socks5EntryData::Udp((_, udp_client_key)) => {
                        let keep = udp_client_map.contains_key(udp_client_key);
                        if !keep {
                            entry_count.fetch_sub(1, Ordering::Relaxed);
                        }
                        keep
                    }
                    _ => true,
                });

                udp_client_map.shrink_to_fit();
                udp_forward_task.shrink_to_fit();
                entries.shrink_to_fit();
                cancel_tokens.shrink_to_fit();
            }
        });

        Ok(())
    }
}
