#pragma once
#if defined(VIBE_WITH_VSP_QUIC_FFI) && defined(VIBE_HAS_DEAR_IMGUI)
  #include "file_picker_rules.h"
  #include "src/vibe_quic/vibe_quic_ffi.h"
  #include "stage_file_picker.h"
  #include "ui_messages.h"

  #include <atomic>
  #include <chrono>
  #include <imgui.h>
  #include <memory>
  #include <mutex>
  #include <nlohmann/json.hpp>
  #include <string>
  #include <thread>
  #include <vector>

namespace vibe::stage {
  // Directory enumeration and resumable downloads never run on the present thread.
  class StageRemoteFiles {
    using Json = nlohmann::json;
    enum class StatusKind {
      None,
      Receiving,
      Sending,
      Cancelled,
      ReadDirectory,
      AccessDenied,
      SavedTo,
      Creating,
      CreateFailed
    };
    enum class Action {
      List,
      Download,
      Upload,
      Create
    };

    struct Job {
      std::mutex lock;
      Json reply;
      bool complete = false;
      Action action = Action::List;
      std::atomic<int32_t> stop {0};
      std::atomic<uint64_t> done {0}, total {0};
    };

    // The worker holds a shared_ptr for the entire synchronous FFI call.
    static int32_t report(uintptr_t context, uint64_t done, uint64_t total) noexcept {
      auto &job = *reinterpret_cast<Job *>(context);
      job.done.store(done, std::memory_order_relaxed);
      job.total.store(total, std::memory_order_relaxed);
      return job.stop.load(std::memory_order_relaxed);
    }

    StageFilePicker picker_;
    std::string upload_base_;
    std::shared_ptr<Job> pending_;
    Json listing_;
    StatusKind status_kind_ = StatusKind::None;
    std::string saved_path_;
    uint64_t client_ = 0;
    std::string save_dir_, last_folder_;
    ImVec2 position_ {}, extent_ {};
    bool positioned_ = false, restore_folder_ = false;
    bool editing_ = false, focus_name_ = false;
    char folder_name_[1024] {};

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

    void request(std::string path, Action action = Action::List, bool folder = false, std::string name = {}, std::vector<std::string> sources = {}) {
      if (pending_ || !client_ || picker_.busy()) {
        return;
      }
      if (action == Action::Upload && (sources.empty() || !file_ui::valid_remote_parent(path))) {
        return;
      }
      if (action == Action::Create &&
          (!file_ui::valid_remote_parent(path) || !file_ui::valid_folder_name(name))) {
        return;
      }
      if (action != Action::Create) {
        editing_ = false;
      }
      pending_ = std::make_shared<Job>();
      pending_->action = action;
      status_kind_ = action == Action::Upload   ? StatusKind::Sending :
                     action == Action::Create   ? StatusKind::Creating :
                     action == Action::Download ? StatusKind::Receiving :
                                                  StatusKind::ReadDirectory;
      saved_path_.clear();
      std::thread([job = pending_, client = client_, path = std::move(path), name = std::move(name), sources = std::move(sources), folder, dir = save_dir_] {
        Json value;
        auto decode = [](char *data) {
          std::unique_ptr<char, decltype(&vibe_free_string)> raw(data, &vibe_free_string);
          return raw ? Json::parse(raw.get(), nullptr, false) : Json();
        };
        if (job->action == Action::Create) {
          value["ok"] = vibe_file_mkdir(client, 1, path.c_str(), name.c_str()) == 0;
        } else if (job->action == Action::List) {
          value = decode(vibe_file_list_dir_json(client, 1, path.c_str()));
        } else {
          const bool upload = job->action == Action::Upload;
          auto transfer = [&](const std::string &local) {
            return decode(vibe_client_transfer_item_json(client, local.c_str(), path.c_str(), upload, folder, &report, reinterpret_cast<uintptr_t>(job.get())));
          };
          if (upload) {
            for (const auto &source : sources) {
              if (job->stop.load() != 0) {
                value = Json {{"ok", false}, {"cancelled", true}};
                break;
              }
              value = transfer(source);
              if (!value.is_object() || !value.value("ok", false)) {
                break;
              }
            }
          } else {
            value = transfer(dir);
          }
        }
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
        if (restore && job->action == Action::List) {
          last_folder_.clear();
          listing_.clear();
          request("");
          return;
        }
        status_kind_ = r.is_object() && r.value("cancelled", false) ? StatusKind::Cancelled :
                       job->action == Action::Create                ? StatusKind::CreateFailed :
                                                                      StatusKind::AccessDenied;
        saved_path_.clear();
      } else if (job->action == Action::Create || job->action == Action::Upload) {
        request(last_folder_);
      } else if (job->action == Action::Download) {
        status_kind_ = StatusKind::SavedTo;
        saved_path_ = r.value("saved", save_dir_);
      } else {
        last_folder_ = r.value("path", "");
        listing_ = std::move(r);
        status_kind_ = StatusKind::None;
        saved_path_.clear();
      }
    }

    void new_folder() {
      if (!file_ui::valid_remote_parent(last_folder_)) {
        return;
      }
      if (!editing_) {
        ImGui::SameLine();
        if (ImGui::SmallButton(vv::ui::new_folder())) {
          editing_ = focus_name_ = true;
          folder_name_[0] = 0;
          status_kind_ = StatusKind::None;
        }
        return;
      }
      if (focus_name_) {
        ImGui::SetKeyboardFocusHere();
        focus_name_ = false;
      }
      ImGui::SetNextItemWidth(-1);
      const bool enter = ImGui::InputTextWithHint("##new_folder", vv::ui::folder_name(), folder_name_, sizeof folder_name_, ImGuiInputTextFlags_EnterReturnsTrue);
      const bool valid = file_ui::valid_folder_name(folder_name_);
      bool duplicate = false;
      if (valid && listing_.contains("entries")) {
        for (const auto &entry : listing_["entries"]) {
          if (entry.is_object() && entry.value("name", "") == folder_name_) {
            duplicate = true;
            break;
          }
        }
      }
      ImGui::BeginDisabled(!valid || duplicate);
      const bool submit = ImGui::Button(vv::ui::create_folder());
      ImGui::EndDisabled();
      ImGui::SameLine();
      if (ImGui::Button(vv::ui::cancel())) {
        editing_ = false;
        status_kind_ = StatusKind::None;
      } else if (valid && !duplicate && (enter || submit)) {
        request(last_folder_, Action::Create, false, folder_name_);
      } else if (folder_name_[0] && (!valid || duplicate)) {
        ImGui::TextWrapped("%s", duplicate ? vv::ui::folder_exists() : vv::ui::folder_name_invalid());
      }
    }

    std::string render_status() const {
      switch (status_kind_) {
        case StatusKind::Receiving:
          return ::vv::ui::receiving();
        case StatusKind::Sending:
          return ::vv::ui::sending_files();
        case StatusKind::Cancelled:
          return ::vv::ui::file_interrupted();
        case StatusKind::ReadDirectory:
          return ::vv::ui::read_directory();
        case StatusKind::Creating:
          return ::vv::ui::creating_folder();
        case StatusKind::CreateFailed:
          return ::vv::ui::create_folder_failed();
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
    ~StageRemoteFiles() {
      reset();
    }

    void reset() {
      picker_.reset();
      upload_base_.clear();
      if (pending_) {
        int32_t running = 0;
        pending_->stop.compare_exchange_strong(running, 2);
      }
      pending_.reset();
      restore_folder_ = false;
      editing_ = focus_name_ = false;
      last_folder_.clear();
      client_ = 0;
      listing_.clear();
      status_kind_ = StatusKind::None;
      saved_path_.clear();
    }

    void poll_picker(uint64_t client) {
      if (!picker_.busy()) {
        return;
      }
      if (!client || client != client_) {
        reset();
        return;
      }
      auto sources = picker_.take();
      if (!sources.empty()) {
        request(upload_base_, Action::Upload, false, {}, std::move(sources));
      }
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
      ImGui::BeginDisabled(bool(pending_) || picker_.busy());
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
      new_folder();
      if (file_ui::valid_remote_parent(last_folder_) && !editing_) {
        if (ImGui::SmallButton(::vv::ui::upload_here())) {
          ImGui::OpenPopup("##send_here");
        }
        if (ImGui::BeginPopup("##send_here")) {
          ImGui::TextWrapped("%s", last_folder_.c_str());
          const bool files = ImGui::Selectable(::vv::ui::choose_files());
          const bool folder = ImGui::Selectable(::vv::ui::choose_folder());
          if (files || folder) {
            upload_base_ = last_folder_;
            if (!picker_.open(folder)) {
              status_kind_ = StatusKind::AccessDenied;
            }
          }
          ImGui::EndPopup();
        }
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
                request(path, Action::Download, folder);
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
            if (root) {
              const auto space = file_ui::capacity_label(entry.value("free_bytes", uint64_t {}), entry.value("total_bytes", uint64_t {}));
              if (!space.empty()) {
                ImGui::SameLine();
                ImGui::TextDisabled("%s", space.c_str());
              }
            }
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
      if (pending_ && (pending_->action == Action::Download || pending_->action == Action::Upload)) {
        const auto total = pending_->total.load();
        if (total) {
          const auto done = std::min(total, pending_->done.load());
          ImGui::ProgressBar(static_cast<float>(double(done) / double(total)), ImVec2(-1, 0));
        }
        ImGui::BeginDisabled(pending_->stop.load() != 0);
        if (ImGui::Button(::vv::ui::cancel())) {
          pending_->stop.store(1);
        }
        ImGui::EndDisabled();
        ImGui::SameLine();
      }
      ImGui::TextDisabled("%s", ::vv::ui::drop_files());
      if (ImGui::Button(::vv::ui::close())) {
        ImGui::CloseCurrentPopup();
      }
      ImGui::EndPopup();
    }
  };
}  // namespace vibe::stage
#endif
