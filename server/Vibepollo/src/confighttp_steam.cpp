/** @file src/confighttp_steam.cpp */

#include "config.h"
#include "config_steam.h"
#include "confighttp.h"
#include "file_handler.h"
#include "platform/common.h"
#include "process_catalog.h"
#include "steam_artwork.h"
#include "steam_integration.h"
#include "steam_sync_policy.h"

#include <algorithm>
#include <cctype>
#include <cstdint>
#include <nlohmann/json.hpp>
#include <shared_mutex>
#include <Simple-Web-Server/server_https.hpp>
#include <sstream>

namespace confighttp {
  using resp_https_t = std::shared_ptr<typename SimpleWeb::ServerBase<SimpleWeb::HTTPS>::Response>;
  using req_https_t = std::shared_ptr<typename SimpleWeb::ServerBase<SimpleWeb::HTTPS>::Request>;
  bool authenticate(resp_https_t response, req_https_t request);
  bool check_content_type(resp_https_t response, req_https_t request, const std::string_view &contentType);
  void send_response(resp_https_t response, const nlohmann::json &output_tree);
  void bad_request(resp_https_t response, req_https_t request, const std::string &error_message = "Bad Request");
  void service_unavailable(resp_https_t response, const std::string &error_message);
  void gateway_timeout(resp_https_t response, const std::string &error_message);

  namespace {
    // Hot apply can replace both the exclusions vector and the application
    // catalog path. Never hold the gate during discovery or artwork downloads.
    auto steam_snapshot() {
      auto gate = config::acquire_apply_read_gate();
      return std::pair {config::steam, config::stream.file_apps};
    }

    bool same_sync_settings(const config::steam_t &a, const config::steam_t &b) {
      return a.enabled == b.enabled && a.sync_all_installed == b.sync_all_installed &&
             a.recent_games == b.recent_games && a.recent_max_age_days == b.recent_max_age_days &&
             a.autosync_remove_uninstalled == b.autosync_remove_uninstalled && a.include_tools == b.include_tools &&
             std::equal(a.exclude_games_meta.begin(), a.exclude_games_meta.end(), b.exclude_games_meta.begin(),
                        b.exclude_games_meta.end(), [](const auto &x, const auto &y) { return x.id == y.id && x.name == y.name; });
    }

    nlohmann::json game_json(const platf::steam::game_t &game, bool include_tools) {
      nlohmann::json out;
      out["appid"] = game.app_id;
      out["steam_id"] = std::to_string(game.app_id);
      out["stable_id"] = game.stable_id;
      out["name"] = game.name;
      out["install_dir"] = game.install_dir.generic_string();
      out["library_path"] = game.library_path.generic_string();
      out["icon_path"] = game.icon_path.generic_string();
      out["header_path"] = game.header_path.generic_string();
      out["portrait_path"] = game.portrait_path.generic_string();
      out["boxart_path"] = game.boxart_path.generic_string();
      out["artwork_path"] = game.artwork_path.generic_string();
      out["artwork_client_path"] = game.artwork_client_path.generic_string();
      out["artwork_format"] = game.artwork_format;
      out["artwork_client_compatible"] = !game.artwork_client_path.empty();
      out["app_type"] = game.app_type;
      out["installed"] = game.installed;
      out["last_played"] = game.last_played;
      out["playtime_minutes"] = game.playtime_minutes;
      out["importable"] = platf::steam::sync::policy::is_importable(game, include_tools);
      out["launch_uri"] = platf::steam::launch_uri(game.app_id);
      return out;
    }
  }  // namespace

  void getSteamStatus(resp_https_t response, req_https_t request) {
    if (!authenticate(response, request)) {
      return;
    }
    try {
      const auto settings = steam_snapshot().first;
      const auto provider_available = platf::steam::available();
      auto found = platf::steam::discover();
      const auto all_importable = platf::steam::sync::policy::filter_games(found, {}, settings.include_tools);
      const auto selected = platf::steam::sync::policy::select_games(
        found,
        settings.sync_all_installed,
        settings.recent_games,
        settings.recent_max_age_days,
        settings.exclude_games_meta,
        settings.include_tools
      );
      const auto selected_importable = platf::steam::sync::policy::filter_games(selected, {}, settings.include_tools);
      const auto filtered = platf::steam::sync::policy::filter_games(selected, settings.exclude_games_meta, settings.include_tools);
      const auto all_filtered = platf::steam::sync::policy::filter_games(found, settings.exclude_games_meta, settings.include_tools);
      nlohmann::json exclusions = nlohmann::json::array();
      for (const auto &entry : settings.exclude_games_meta) {
        exclusions.push_back({{"id", entry.id}, {"name", entry.name}});
      }
      nlohmann::json out {{"status", true}, {"provider", "steam"}, {"enabled", settings.enabled}, {"forced", false}, {"available", provider_available}, {"game_count", found.size()}, {"importable_game_count", filtered.size()}, {"tool_game_count", found.size() - all_importable.size()}, {"excluded_game_count", all_importable.size() - all_filtered.size()}, {"selected_game_count", selected_importable.size()}, {"exclude_games", std::move(exclusions)}, {"auto_sync", settings.auto_sync}, {"sync_all_installed", settings.sync_all_installed}, {"recent_games", settings.recent_games}, {"recent_max_age_days", settings.recent_max_age_days}, {"autosync_remove_uninstalled", settings.autosync_remove_uninstalled}, {"include_tools", settings.include_tools}};
#if defined(__linux__)
      out["forced"] = true;
      out["playnite_available"] = false;
#else
      out["playnite_available"] = true;
#endif
      send_response(response, out);
    } catch (const std::exception &error) {
      bad_request(response, request, error.what());
    }
  }

  void getSteamGames(resp_https_t response, req_https_t request) {
    if (!authenticate(response, request)) {
      return;
    }
    try {
      const auto settings = steam_snapshot().first;
      nlohmann::json out {{"status", true}, {"enabled", settings.enabled}, {"games", nlohmann::json::array()}};
      auto games = platf::steam::discover_catalog();
      // Prepare only the selected game's cover. Browsing a large library
      // must not download or convert artwork for every search result.
      const auto query = request->parse_query_string();
      if (const auto selected = query.find("appid"); selected != query.end()) {
        std::erase_if(games, [&](const auto &game) {
          return std::to_string(game.app_id) != selected->second;
        });
        platf::steam::artwork::prepare(games, platf::appdata());
      }
      for (const auto &game : games) {
        auto item = game_json(game, settings.include_tools);
        item["excluded"] = std::find_if(settings.exclude_games_meta.begin(), settings.exclude_games_meta.end(), [&game](const auto &entry) {
                             return (!entry.id.empty() && entry.id == std::to_string(game.app_id)) ||
                                    (entry.id.empty() && !entry.name.empty() && entry.name == game.name);
                           }) != settings.exclude_games_meta.end();
        item["filtered"] = !platf::steam::sync::policy::is_importable(game, settings.include_tools);
        out["games"].push_back(std::move(item));
      }
      send_response(response, out);
    } catch (const std::exception &error) {
      bad_request(response, request, error.what());
    }
  }

  void postSteamForceSync(resp_https_t response, req_https_t request, const std::function<bool()> &cancelled) {
    if (!check_content_type(response, request, "application/json")) {
      return;
    }
    if (!authenticate(response, request)) {
      return;
    }
    const auto [settings, apps_path] = steam_snapshot();
    if (!settings.enabled) {
      bad_request(response, request, "Steam integration is disabled");
      return;
    }
    try {
      if (!platf::steam::available()) {
        bad_request(response, request, "Steam installation was not found");
        return;
      }
      auto catalog = platf::steam::discover_catalog();
      auto found = platf::steam::sync::policy::select_games(
        catalog,
        settings.sync_all_installed,
        settings.recent_games,
        settings.recent_max_age_days,
        settings.exclude_games_meta,
        settings.include_tools
      );
      platf::steam::artwork::prepare(found, platf::appdata(), {}, cancelled);
      if (cancelled()) return gateway_timeout(response, "Steam sync timed out");
      if (!authenticate(response, request)) return;
      bool changed = false;
      {
        std::shared_lock gate {config::apply_gate_mutex(), std::try_to_lock};
        if (!gate || apps_path != config::stream.file_apps || !same_sync_settings(settings, config::steam)) {
          return service_unavailable(response, "Steam settings changed. Retry the sync.");
        }
        std::unique_lock apps_lock {apps_file_mutex(), std::try_to_lock};
        if (!apps_lock) return service_unavailable(response, "Applications are being updated");
        auto root = nlohmann::json::parse(file_handler::read_file(apps_path.c_str()));
        changed = platf::steam::sync::policy::reconcile(
          root, found, !settings.sync_all_installed || settings.autosync_remove_uninstalled,
          settings.exclude_games_meta, settings.include_tools, settings.sync_all_installed ? "installed" : "recent");
        if (cancelled()) return gateway_timeout(response, "Steam sync timed out");
        // Catalog refresh must defer instead of recursively taking our shared gate.
        proc::catalog::config_apply_scope defer_refresh;
        if (changed && !refresh_client_apps_cache(root)) {
          bad_request(response, request, "Unable to save applications");
          return;
        }
      }
      const auto filtered = platf::steam::sync::policy::filter_games(found, settings.exclude_games_meta, settings.include_tools);
      send_response(response, nlohmann::json {{"status", true}, {"changed", changed}, {"game_count", found.size()}, {"importable_game_count", filtered.size()}});
    } catch (const std::exception &error) {
      bad_request(response, request, error.what());
    }
  }

  void postSteamLaunch(resp_https_t response, req_https_t request, const std::function<bool()> &cancelled) {
    if (!check_content_type(response, request, "application/json")) {
      return;
    }
    if (!authenticate(response, request)) {
      return;
    }
    if (!steam_snapshot().first.enabled) {
      bad_request(response, request, "Steam integration is disabled");
      return;
    }
    try {
      std::stringstream stream;
      stream << request->content.rdbuf();
      const auto input = nlohmann::json::parse(stream.str());
      std::uint64_t app_id = 0;
      const auto id = input.contains("appid") ? input["appid"] : input.value("steam_id", nlohmann::json {});
      if (id.is_number_unsigned() || id.is_number_integer()) {
        app_id = id.get<std::uint64_t>();
      } else if (id.is_string()) {
        const auto text = id.get<std::string>();
        if (text.empty() || !std::all_of(text.begin(), text.end(), [](unsigned char c) {
              return std::isdigit(c) != 0;
            })) {
          bad_request(response, request, "Steam app ID must be numeric");
          return;
        }
        app_id = std::stoull(text);
      }
      if (app_id == 0 || app_id > UINT32_MAX) {
        bad_request(response, request, "Invalid Steam app ID or Steam launch failed");
        return;
      }
      const auto requested_id = static_cast<std::uint32_t>(app_id);
      auto games = platf::steam::discover();
      const auto settings = steam_snapshot().first;
      if (!settings.enabled) return bad_request(response, request, "Steam integration is disabled");
      const auto launchable = platf::steam::sync::policy::filter_games(
        games,
        settings.exclude_games_meta,
        settings.include_tools
      );
      const auto installed = std::find_if(launchable.begin(), launchable.end(), [requested_id](const auto &game) {
        return game.app_id == requested_id;
      });
      if (!authenticate(response, request)) return;
      if (cancelled()) return gateway_timeout(response, "Steam launch timed out");
      if (installed == launchable.end() || !platf::steam::launch(requested_id)) {
        bad_request(response, request, "Steam app ID is not installed, is excluded, or Steam launch failed");
        return;
      }
      send_response(response, nlohmann::json {{"status", true}, {"launch_uri", platf::steam::launch_uri(static_cast<std::uint32_t>(app_id))}});
    } catch (const std::exception &error) {
      bad_request(response, request, error.what());
    }
  }
}  // namespace confighttp
