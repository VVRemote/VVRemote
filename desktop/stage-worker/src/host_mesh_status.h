/**
 * @brief Enrich an existing EasyTier snapshot without changing membership or order.
 */
#pragma once

#include <algorithm>
#include <array>
#include <atomic>
#include <cstddef>
#include <cstdint>
#include <future>
#include <mutex>
#include <semaphore>
#include <string>
#include <system_error>
#include <type_traits>
#include <utility>
#include <vector>

#include <nlohmann/json.hpp>

namespace vibe::host_daemon::mesh_status {

  struct Peer {
    const nlohmann::json *source;
    std::string endpoint;
    int rtt_us = -1;
    std::array<char, 65> key {};
  };

  // Share the active work limit across all RPCs. Reserve a slot before
  // launching a helper so overlapping calls cannot create waiting threads.
  inline constexpr std::size_t max_checks = 4;

  struct Slots {
    std::counting_semaphore<max_checks> free {max_checks};

    void lock() {
      free.acquire();
    }

    bool try_lock() {
      return free.try_acquire();
    }

    void unlock() {
      free.release();
    }
  };

  inline Slots slots;

  template<class Query>
  void check(std::vector<Peer> &peers, const Query &query) {
    if (peers.empty()) {
      return;
    }
    std::unique_lock caller(slots);
    std::atomic<std::size_t> next {0};
    const auto work = [&] {
      for (;;) {
        const auto i = next.fetch_add(1, std::memory_order_relaxed);
        if (i >= peers.size()) {
          return;
        }
        auto &peer = peers[i];
        peer.rtt_us = query(peer.endpoint.c_str(), 0, 900U, peer.key.data());
      }
    };
    if (peers.size() == 1) {
      work();
      return;
    }

    std::array<std::future<void>, max_checks - 1> helpers;
    const auto count = std::min(peers.size(), max_checks);
    for (std::size_t i = 1; i < count; ++i) {
      std::unique_lock extra(slots, std::try_to_lock);
      if (!extra.owns_lock()) {
        break;
      }
      try {
        helpers[i - 1] = std::async(std::launch::async, [&, slot = std::move(extra)]() mutable {
          auto held = std::move(slot);
          work();
        });
      } catch (const std::system_error &) {
        // Thread creation failed. The caller and any started helpers drain
        // the same task list, with every peer still visited exactly once.
        break;
      }
    }
    work();
    caller.unlock();
    for (auto &helper : helpers) {
      if (helper.valid()) {
        helper.get();
      }
    }
  }

  template<class Query>
  nlohmann::json checked_peers(const nlohmann::json &report, Query query) {
    const auto &reachable = report.at("reachable_peers");
    std::vector<Peer> peers;
    peers.reserve(reachable.size());
    for (const auto &p : reachable) {
      if (!p.is_object()) {
        continue;
      }
      const auto vip = p.value("virtual_ipv4", std::string {});
      if (!vip.empty()) {
        peers.push_back({&p, vip + ":47999"});
      }
    }
    if constexpr (!std::is_same_v<Query, std::nullptr_t>) {
      check(peers, query);
    }

    // Only the caller builds JSON. Workers write to disjoint fixed-size slots.
    auto out = nlohmann::json::array();
    for (const auto &peer : peers) {
      const auto &p = *peer.source;
      const auto link = p.value("link_kind", std::string("MeteredRelay"));
      const uint64_t fallback = p.contains("rtt_us") && p["rtt_us"].is_number_unsigned() ? p["rtt_us"].get<uint64_t>() : 0ULL;
      const uint64_t us = peer.rtt_us > 0 ? static_cast<uint64_t>(peer.rtt_us) : fallback;
      const uint32_t ms = us > 0 ? std::max(1U, static_cast<uint32_t>((us + 500) / 1000)) : 0U;
      const std::string key = peer.rtt_us > 0 ? peer.key.data() : "";
      out.push_back({
        {"peer_id", p.value("peer_id", 0U)},
        {"hostname", p.value("hostname", std::string {})},
        {"virtual_ipv4", p["virtual_ipv4"]},
        {"endpoint", peer.endpoint},
        {"ed25519_pubkey_hex", key},
        {"ula_endpoint", p.value("ula_endpoint", std::string {})},
        {"link_kind", link},
        // Discovery RPCs may be relayed even when media cannot be relayed.
        {"route_kind", report.value("strict_p2p_only", false) && link == "MeteredRelay" ? std::string("Unknown") : p.value("route_kind", std::string("Unknown"))},
        {"tunnel_proto", p.value("tunnel_proto", std::string {})},
        {"rtt_ms", ms},
        {"vsp_reachable", peer.rtt_us > 0 && key.size() == 64},
      });
    }
    return out;
  }

}  // namespace vibe::host_daemon::mesh_status
