#pragma once

#include "src/vsp_local_ipc_server.h"
#include "src/vibe_quic/vibe_quic_ffi.h"
#include "ui_messages.h"
#include <algorithm>
#include <iterator>
#include <string>
#include <vector>
#include <utility>

namespace vibe::host_daemon {
  using AuthorizedDevices = std::vector<local_ipc::PairedClientRecord>;

  inline std::string client_label(std::string name) {
    const auto first = name.find_first_not_of(" \r\n\t");
    if (first == std::string::npos) return {};
    name = name.substr(first, name.find_last_not_of(" \r\n\t") - first + 1);
    if (name.size() > 256 || std::any_of(name.begin(), name.end(),
        [](unsigned char c) { return c < 32 || c == 127; })) return {};
    return name;
  }

  // Names remain local to the host and apply once to the verified attempt.
  struct PendingClientName {
    uint64_t id = 0;
    std::string value;

    bool apply(uint64_t completed, std::string &name) {
      if (!id || id != completed) return false;
      id = 0;
      if (value.empty() || value == name) return false;
      name = std::move(value);
      return true;
    }
  };

  struct HostClientRecords {
    PendingClientName invitation, pin;

    template<class Save>
    static bool rename(AuthorizedDevices &devices, const std::string &key, const std::string &name, Save save) {
      if (name.empty()) return false;
      for (auto &d : devices) {
        if (d.ed25519_pubkey_hex != key) continue;
        const auto old = d.display_name;
        d.display_name = name;
        if (save()) return true;
        d.display_name = old;
        break;
      }
      return false;
    }

    // Commit from a copy so failed writes cannot grant permissions or
    // consume the local pairing label. Re-pairing cannot undo restrictions.
    template<class Save>
    uint32_t enroll(AuthorizedDevices &devices, const std::string &key, uint32_t requested,
                    uint64_t attempt, Save save) {
      const auto mask = requested & VSP_PERM_ALL_DEFAULT;
      if (!mask || key.size() != 64 || key.find_first_not_of("0123456789abcdef") != std::string::npos)
        return 0;
      auto next = devices;
      auto it = std::find_if(next.begin(), next.end(), [&](const auto &row) {
        return row.ed25519_pubkey_hex == key;
      });
      if (it == next.end()) {
        next.push_back({key, ::vv::ui::authorized_device() + key.substr(0, 8) + ")", mask, false, 0});
        it = std::prev(next.end());
      }
      const auto allowed = it->permissions_mask & mask;
      if (!allowed) return 0;
      it->permissions_mask = allowed;
      auto labels = *this;
      labels.invitation.apply(attempt, it->display_name);
      labels.pin.apply(attempt, it->display_name);
      if (!save(next)) return 0;
      devices.swap(next);
      *this = std::move(labels);
      return allowed;
    }

    bool merge(AuthorizedDevices &devices, const nlohmann::json &entry) {
      auto key = entry.value("ed25519_pubkey_hex", std::string{});
      if (key.size() != 64 || key.find_first_not_of("0123456789abcdefABCDEF") != std::string::npos)
        return false;
      for (auto &c : key) if (c >= 'A' && c <= 'F') c += 'a' - 'A';
      auto it = std::find_if(devices.begin(), devices.end(), [&](const auto &d) {
        return d.ed25519_pubkey_hex == key;
      });
      // Only enroll() can add a grant. Polls must not recreate a removed
      // device from an old runtime snapshot.
      if (it == devices.end()) return false;
      const auto pairing = entry.value("pairing_id", uint64_t{0});
      bool changed = invitation.apply(pairing, it->display_name);
      changed |= pin.apply(pairing, it->display_name);
      const auto access = entry.value("last_access_unix_sec", uint64_t{0});
      if (access > it->last_seen_unix_sec) {
        it->last_seen_unix_sec = access;
        changed = true;
      }
      return changed;
    }
  };
}
