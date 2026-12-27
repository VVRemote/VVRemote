#pragma once
#include <cstdint>
#include <tuple>

namespace vibe::host_daemon::lan {
  // All addresses are in host byte order. Don't use network names or
  // adapter enumeration order to identify a usable LAN.
  constexpr bool eligible(uint32_t ip) {
    const auto a = ip >> 24, b = (ip >> 16) & 255U;
    if (!a || a == 127 || a >= 224 || (a == 169 && b == 254)) {
      return false;
    }
    if (a == 198 && (b == 18 || b == 19)) {
      return false;
    }
    if (a == 10 && (b == 144 || b == 126)) {
      return false;
    }
    return !(a == 100 && b >= 64 && b <= 127);
  }

  constexpr bool private_ip(uint32_t ip) {
    return ip >> 24 == 10 || ip >> 20 == 0xac1 || ip >> 16 == 0xc0a8;
  }

  struct Candidate {
    uint32_t address;
    bool hardware;
    uint32_t interface_metric;
    uint8_t prefix;
    uint64_t route_metric = UINT64_MAX;

    // For several source addresses on one interface, prefer the subnet
    // containing the gateway. A LAN without a default route is still usable.
    constexpr void consider_gateway(uint32_t gateway, uint32_t metric) {
      if (!gateway || !prefix || prefix > 32 || ((address ^ gateway) >> (32 - prefix))) {
        return;
      }
      const auto total = uint64_t(interface_metric) + metric;
      if (total < route_metric) {
        route_metric = total;
      }
    }

    constexpr auto rank() const {
      return std::tuple {!hardware, route_metric == UINT64_MAX, !private_ip(address), route_metric, interface_metric, address};
    }
  };

  class Selection {
    Candidate best_ {};

  public:
    constexpr void consider(const Candidate &candidate) {
      if (eligible(candidate.address) && (!best_.address || candidate.rank() < best_.rank())) {
        best_ = candidate;
      }
    }

    constexpr uint32_t address() const {
      return best_.address;
    }
  };
}  // namespace vibe::host_daemon::lan
