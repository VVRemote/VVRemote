#pragma once
#if defined(VIBE_WITH_VSP_QUIC_FFI) && defined(VIBE_HAS_DEAR_IMGUI)
  #include "src/vibe_quic/vibe_quic_ffi.h"
  #include "ui_messages.h"

  #include <chrono>
  #include <imgui.h>
  #include <memory>
  #include <mutex>
  #include <nlohmann/json.hpp>
  #include <string>
  #include <thread>

namespace vibe::stage {
  // Directory enumeration and resumable downloads never run on the present thread.
  class StageRemoteFiles {
    using Json = nlohmann::json;
    enum class StatusKind {
      None,
      Receiving,
      ReadDirectory,
      AccessDenied,
      SavedTo
    };

    struct Job {
      std::mutex lock;
      Json reply;
      bool complete = false, download = false;
    };

    std::shared_ptr<Job> pending_;
    Json listing_;
    StatusKind status_kind_ = StatusKind::None;
    std::string saved_path_;
    uint64_t client_ = 0;
    std::string save_dir_, last_folder_;
    ImVec2 position_ {}, extent_ {};
    bool positioned_ = false, restore_folder_ = false;

    void reopen() {
      if (!pending_) {
        restore_folder_ = !last_folder_.empty();
        request(last_folder_);
      }
    }

    void place(const ImVec2 &display) {
      if (!positioned_) {
        const float w = std::min(display.x * .72f, 540.f);
        position_ = {display.x - w - 48.f, display.y * .14f};
        extent_ = {w + 20.f, std::min(display.y * .75f, 510.f)};
        positioned_ = true;
      }
      position_.x = std::clamp(position_.x, 0.f, std::max(display.x - extent_.x, 0.f));
      position_.y = std::clamp(position_.y, 0.f, std::max(display.y - extent_.y, 0.f));
      ImGui::SetNextWindowPos(position_, ImGuiCond_Always);
    }

    void request(std::string path, bool download = false, bool folder = false) {
      if (pending_ || !client_) {
        return;
      }
      pending_ = std::make_shared<Job>();
      pending_->download = download;
      status_kind_ = download ? StatusKind::Receiving : StatusKind::ReadDirectory;
      saved_path_.clear();
      std::thread([job = pending_, client = client_, path = std::move(path), download, folder, dir = save_dir_] {
        std::unique_ptr<char, decltype(&vibe_free_string)> raw(
          download ? vibe_client_download_item_json(client, path.c_str(), folder, dir.c_str()) : vibe_file_list_dir_json(client, 1, path.c_str()),
          &vibe_free_string
        );
        auto value = raw ? Json::parse(raw.get(), nullptr, false) : Json {};
        std::lock_guard guard(job->lock);
        job->reply = std::move(value);
        job->complete = true;
      }).detach();
    }

    void take_ready() {
      if (!pending_) {
        return;
      }
      auto job = pending_;
      std::unique_lock guard(job->lock, std::try_to_lock);
      if (!guard || !job->complete) {
        return;
      }
      pending_.reset();
      auto &r = job->reply;
      const bool restore = restore_folder_;
      restore_folder_ = false;
      if (!r.is_object() || r.value("ok", false) != true) {
        if (restore && !job->download) {
          last_folder_.clear();
          listing_.clear();
          request("");
          return;
        }
        status_kind_ = StatusKind::AccessDenied;
        saved_path_.clear();
      } else if (job->download) {
        status_kind_ = StatusKind::SavedTo;
        saved_path_ = r.value("saved", save_dir_);
      } else {
        last_folder_ = r.value("path", "");
        listing_ = std::move(r);
        status_kind_ = StatusKind::None;
        saved_path_.clear();
      }
    }

    std::string render_status() const {
      switch (status_kind_) {
        case StatusKind::Receiving:
          return ::vv::ui::receiving();
        case StatusKind::ReadDirectory:
          return ::vv::ui::read_directory();
        case StatusKind::AccessDenied:
          return ::vv::ui::access_denied();
        case StatusKind::SavedTo:
          return std::string(::vv::ui::saved_to()) + saved_path_;
        case StatusKind::None:
        default:
          return {};
      }
    }

  public:
    void reset() {
      pending_.reset();
      restore_folder_ = false;
      client_ = 0;
      listing_.clear();
      status_kind_ = StatusKind::None;
      saved_path_.clear();
    }

    void show(uint64_t client, const std::string &dir, float button_width = 0.f) {
      if (client_ != client) {
        reset();
        client_ = client;
        save_dir_ = dir;
      }
      take_ready();
      if (ImGui::Button(::vv::ui::get_files(), {button_width, 0})) {
        ImGui::OpenPopup("###host_files");
        reopen();
      }
      if (!ImGui::IsPopupOpen("###host_files")) {
        return;
      }
      const auto display = ImGui::GetIO().DisplaySize;
      place(display);
      const std::string popup_id = std::string(::vv::ui::host_files()) + "###host_files";
      if (!ImGui::BeginPopup(popup_id.c_str(), ImGuiWindowFlags_NoMove)) {
        return;
      }
      extent_ = ImGui::GetWindowSize();
      ImGui::Button(::vv::ui::host_files(), ImVec2(-1, 0));
      if (ImGui::IsItemHovered() || ImGui::IsItemActive()) {
        ImGui::SetMouseCursor(ImGuiMouseCursor_ResizeAll);
      }
      if (ImGui::IsItemActive() && ImGui::IsMouseDragging(ImGuiMouseButton_Left)) {
        position_.x += ImGui::GetIO().MouseDelta.x;
        position_.y += ImGui::GetIO().MouseDelta.y;
      }
      ImGui::BeginDisabled(bool(pending_));
      if (ImGui::SmallButton(::vv::ui::locations())) {
        request("");
      }
      ImGui::SameLine();
      if (ImGui::SmallButton(::vv::ui::parent_folder())) {
        request(listing_.is_object() ? listing_.value("parent", "") : "");
      }
      ImGui::SameLine();
      if (ImGui::SmallButton(::vv::ui::refresh())) {
        reopen();
      }
      ImGui::BeginChild("##entries", ImVec2(std::min(display.x * .72f, 540.f), std::min(display.y * .50f, 330.f)));
      if (listing_.is_object()) {
        auto current = listing_.value("path", "");
        if (!current.empty()) {
          ImGui::TextWrapped("%s", current.c_str());
        }
        int id = 0;
        for (auto key : {"quick_dirs", "drives", "entries"}) {
          const auto list = listing_.find(key);
          if (list == listing_.end() || !list->is_array()) {
            continue;
          }
          for (const auto &entry : *list) {
            if (!entry.is_object()) {
              continue;
            }
            const auto label = entry.value("label", entry.value("name", ""));
            if (label.empty()) {
              continue;
            }
            auto path = entry.value("path", "");
            const bool root = !path.empty();
            if (!root) {
              if (current.empty() || label == "." || label == ".." || label.find_first_of("/\\") != std::string::npos) {
                continue;
              }
              path = current;
              if (path.back() != '/' && path.back() != '\\') {
                path += current.find('\\') != std::string::npos ? '\\' : '/';
              }
              path += label;
            }
            const bool folder = root || entry.value("is_dir", false);
            ImGui::PushID(id++);
            if (!root) {
              if (ImGui::SmallButton(::vv::ui::receive())) {
                request(path, true, folder);
              }
              ImGui::SameLine();
            }
            if (folder) {
              if (ImGui::SmallButton(::vv::ui::open())) {
                request(path);
              }
              ImGui::SameLine();
            }
            ImGui::TextUnformatted(label.c_str());
            ImGui::PopID();
          }
        }
      }
      ImGui::EndChild();
      ImGui::EndDisabled();
      const std::string status_text = render_status();
      if (!status_text.empty()) {
        ImGui::TextWrapped("%s", status_text.c_str());
      }
      ImGui::TextDisabled(::vv::ui::drop_files());
      if (ImGui::Button(::vv::ui::close())) {
        ImGui::CloseCurrentPopup();
      }
      ImGui::EndPopup();
    }
  };
}  // namespace vibe::stage
#endif
