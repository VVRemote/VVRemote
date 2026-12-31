#pragma once

#include "host_client_records.h"
#include "host_experiments.h"
#include "host_mesh_settings.h"
#include <stdexcept>

namespace vibe::host_daemon {
  // Decode the entire file before replacing any part of the live state.
  // The caller owns the lock and validates the associated host identity.
  struct HostStateSnapshot {
    bool enabled = true;
    std::string fingerprint;
    nlohmann::json config;
    AuthorizedDevices clients;
    std::vector<local_ipc::HostAppEntry> apps;

    static std::string normalized_key(std::string key) {
      if (key.size() != 64 || key.find_first_not_of("0123456789abcdefABCDEF") != std::string::npos)
        throw std::runtime_error("Invalid saved device identity");
      for (auto &c : key) if (c >= 'A' && c <= 'F') c += 'a' - 'A';
      return key;
    }

    static HostStateSnapshot decode(const std::string &data, const nlohmann::json &defaults,
                                    const std::vector<local_ipc::HostAppEntry> &default_apps) {
      auto root = nlohmann::json::parse(data);
      if (!root.is_object() || (root.contains("clients") && !root.at("clients").is_array()) ||
          (root.contains("apps") && !root.at("apps").is_array()) ||
          (root.contains("config") && !root.at("config").is_object()))
        throw std::runtime_error("Invalid host state");

      HostStateSnapshot next;
      next.enabled = root.value("host_enabled", true);
      auto fp = root.value("host_ed25519_pubkey_hex", std::string{});
      if (!fp.empty()) next.fingerprint = normalized_key(std::move(fp));
      next.config = defaults;
      if (root.contains("config")) {
        auto &config = root.at("config");
        migrate_mesh_defaults(config);
        if (!config.contains("easytier_transport_policy")) config["easytier_enable_upnp"] = false;
        for (auto it = config.begin(); it != config.end(); ++it) {
          if (it.key() != "vsp_allow_winlogon_secure_desktop" && it.key() != "download_dir" &&
              !HostExperiments::retired(it.key())) next.config[it.key()] = it.value();
        }
      }
      if (root.contains("clients")) {
        for (const auto &item : root.at("clients")) {
          const auto key = normalized_key(item.at("ed25519_pubkey_hex").get<std::string>());
          if (std::any_of(next.clients.begin(), next.clients.end(), [&](const auto &c) {
              return c.ed25519_pubkey_hex == key;
          })) throw std::runtime_error("Duplicate host authorization");
          next.clients.push_back({
            key, item.value("display_name", ::vv::ui::authorized_device() + key.substr(0, 8) + ")"),
            item.value("permissions_mask", VSP_PERM_ALL_DEFAULT) & VSP_PERM_ALL_DEFAULT, false,
            item.value("last_access_unix_sec", uint64_t{0})
          });
        }
      }
      if (!root.contains("apps")) {
        next.apps = default_apps;
      } else {
        for (const auto &a : root.at("apps")) {
          next.apps.push_back({
            a.value("id", std::string("app")), a.value("name", std::string("App")),
            a.value("cmd", std::string{}), a.value("working_dir", std::string{}),
            a.value("image_path", std::string("app")), a.value("allow_virtual_display", true),
            a.value("force_hdr10", false)
          });
        }
      }
      return next;
    }

    static std::string encode(bool enabled, const std::string &key, const nlohmann::json &config,
                              const AuthorizedDevices &clients, const std::vector<local_ipc::HostAppEntry> &apps) {
      nlohmann::json grants = nlohmann::json::array(), programs = nlohmann::json::array();
      for (const auto &c : clients) {
        grants.push_back({
          {"ed25519_pubkey_hex", c.ed25519_pubkey_hex}, {"display_name", c.display_name},
          {"permissions_mask", c.permissions_mask}, {"last_access_unix_sec", c.last_seen_unix_sec}
        });
      }
      for (const auto &a : apps) {
        programs.push_back({
          {"id", a.id}, {"name", a.name}, {"cmd", a.cmd}, {"working_dir", a.working_dir},
          {"image_path", a.image_path}, {"allow_virtual_display", a.allow_virtual_display},
          {"force_hdr10", a.force_hdr10}
        });
      }
      return nlohmann::json{
        {"host_enabled", enabled}, {"host_ed25519_pubkey_hex", key}, {"config", config},
        {"clients", std::move(grants)}, {"apps", std::move(programs)}
      }.dump(2);
    }
  };
}
