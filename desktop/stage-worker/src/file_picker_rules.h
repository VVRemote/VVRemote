#pragma once
#include "ui_messages.h"

#include <algorithm>
#include <cstdint>
#include <cstdio>
#include <nlohmann/json.hpp>
#include <optional>
#include <string>
#include <string_view>

namespace vibe::file_ui {
  inline bool valid_remote_parent(std::string_view path) {
    const bool drive = path.size() >= 3 && path[1] == ':' && (path[2] == '/' || path[2] == '\\') && ((path[0] >= 'A' && path[0] <= 'Z') || (path[0] >= 'a' && path[0] <= 'z'));
    if (!drive && (!path.starts_with('/') || path.starts_with("//"))) {
      return false;
    }
    if (path.ends_with(' ') || std::any_of(path.begin(), path.end(), [](unsigned char c) {
          return c < 32 || c == 127;
        })) {
      return false;
    }
    while (!path.empty()) {
      const auto pos = path.find_first_of("/\\");
      const auto part = path.substr(0, pos);
      if (part == "." || part == "..") {
        return false;
      }
      if (pos == std::string_view::npos) {
        break;
      }
      path.remove_prefix(pos + 1);
    }
    return true;
  }

  inline bool valid_folder_name(std::string_view name) {
    return !name.empty() && name != "." && name != ".." && !name.starts_with(".vsp_part_") &&
           !name.starts_with(' ') && !name.ends_with(' ') &&
           name.find_first_of("/\\:") == std::string_view::npos &&
           std::none_of(name.begin(), name.end(), [](unsigned char c) {
             return c < 32 || c == 127;
           });
  }

  inline std::string capacity_label(uint64_t available, uint64_t total) {
    if (!total || available > total) {
      return {};
    }
    auto units = [](uint64_t bytes) {
      double value = static_cast<double>(bytes);
      const char *suffix[] = {"B", "KB", "MB", "GB", "TB", "PB"};
      int i = 0;
      while (value >= 1024 && i < 5) {
        value /= 1024;
        ++i;
      }
      char text[32] {};
      std::snprintf(text, sizeof text, i ? "%.1f %s" : "%.0f %s", value, suffix[i]);
      return std::string(text);
    };
    char text[128] {};
    std::snprintf(text, sizeof text, vv::ui::available_space(), units(available).c_str(), units(total).c_str());
    return text;
  }

  struct Completion {
    std::string heading, filename;
  };

  inline Completion completion(bool folder, std::string name) {
    // Display only the leaf, as plain text. Do not use a remote title as a
    // command, a markup string or a path to open.
    const auto slash = name.find_last_of("/\\");
    if (slash != std::string::npos) {
      name.erase(0, slash + 1);
    }
    for (char &ch : name) {
      if (static_cast<unsigned char>(ch) < 32 || ch == 127) {
        ch = ' ';
      }
    }
    return {folder ? vv::ui::folder_done() : vv::ui::file_done(), std::move(name)};
  }

  inline std::optional<Completion> transfer_notice(uint32_t kind, bool folder, std::string title, std::string path, uint32_t files) {
    if (kind != 2 && kind != 3) {
      return std::nullopt;
    }
    auto message = completion(folder, kind == 2 && !path.empty() ? std::move(path) : std::move(title));
    if (kind == 3) {
      message.heading = vv::ui::file_interrupted();
    } else if (folder && files > 1) {
      char heading[128] {};
      std::snprintf(heading, sizeof heading, vv::ui::folder_done_count(), unsigned(files));
      message.heading = heading;
    }
    return message;
  }

  inline std::optional<Completion> transfer_notice(const std::string &payload) {
    const auto j = nlohmann::json::parse(payload, nullptr, false);
    if (!j.is_object() || !j.contains("kind") || !j["kind"].is_number_unsigned() ||
        (j["kind"] != 2 && j["kind"] != 3)) {
      return std::nullopt;
    }
    const auto count = j.find("total_files");
    if (count != j.end() && (!count->is_number_unsigned() || *count > UINT32_MAX)) {
      return std::nullopt;
    }
    const auto folder = j.find("is_folder");
    const auto name = j.find("title");
    const auto path = j.find("saved_path");
    if ((folder != j.end() && !folder->is_boolean()) ||
        (name != j.end() && !name->is_string()) || (path != j.end() && !path->is_string())) {
      return std::nullopt;
    }
    return transfer_notice(j["kind"].get<uint32_t>(), j.value("is_folder", false), j.value("title", ""), j.value("saved_path", ""), j.value("total_files", 1U));
  }
}  // namespace vibe::file_ui
