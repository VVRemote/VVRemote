#pragma once
#if defined(VIBE_WITH_VSP_QUIC_FFI) && defined(VIBE_HAS_DEAR_IMGUI)
#include "ui_messages.h"
#include "src/vibe_quic/vibe_quic_ffi.h"
#include <imgui.h>
#include <nlohmann/json.hpp>
#include <chrono>
#include <memory>
#include <mutex>
#include <thread>

namespace vibe::stage {
  // Directory enumeration and resumable downloads never run on the present thread.
  class StageRemoteFiles {
    using Json = nlohmann::json;
    struct Job { std::mutex lock; Json reply; bool complete=false, download=false; };
    std::shared_ptr<Job> pending_;
    Json listing_;
    std::string status_;
    uint64_t client_ = 0;
    std::string save_dir_;

    void request(std::string path, bool download=false, bool folder=false) {
      if (pending_ || !client_) return;
      pending_ = std::make_shared<Job>();
      pending_->download = download;
      status_ = download ? ::vv::ui::receiving() : ::vv::ui::read_directory();
      std::thread([job=pending_, client=client_, path=std::move(path), download, folder, dir=save_dir_] {
        std::unique_ptr<char, decltype(&vibe_free_string)> raw(
            download ? vibe_client_download_item_json(client,path.c_str(),folder,dir.c_str())
                     : vibe_file_list_dir_json(client,1,path.c_str()), &vibe_free_string);
        auto value = raw ? Json::parse(raw.get(),nullptr,false) : Json{};
        std::lock_guard guard(job->lock);
        job->reply = std::move(value);
        job->complete = true;
      }).detach();
    }

    void take_ready() {
      if (!pending_) return;
      auto job = pending_;
      std::unique_lock guard(job->lock,std::try_to_lock);
      if (!guard || !job->complete) return;
      pending_.reset();
      auto &r = job->reply;
      if (!r.is_object() || r.value("ok",false) != true) {
        status_ = ::vv::ui::access_denied();
      } else if (job->download) {
        status_ = ::vv::ui::saved_to() + r.value("saved",save_dir_);
      } else {
        listing_ = std::move(r);
        status_.clear();
      }
    }
  public:
    void reset() {
      pending_.reset();
      client_ = 0;
      listing_.clear();
      status_.clear();
    }
    void show(uint64_t client, const std::string &dir) {
      if (client_ != client) { reset(); client_ = client; save_dir_ = dir; }
      take_ready();
      if (ImGui::Button(::vv::ui::get_files())) {
        ImGui::OpenPopup(::vv::ui::host_files());
        if (listing_.empty() && !pending_) request("");
      }
      if (!ImGui::BeginPopup(::vv::ui::host_files())) return;
      ImGui::BeginDisabled(bool(pending_));
      if (ImGui::SmallButton(::vv::ui::locations())) request("");
      ImGui::SameLine();
      if (ImGui::SmallButton(::vv::ui::parent_folder())) request(listing_.is_object() ? listing_.value("parent","") : "");
      ImGui::SameLine();
      if (ImGui::SmallButton(::vv::ui::refresh())) request(listing_.is_object() ? listing_.value("path","") : "");
      const auto display = ImGui::GetIO().DisplaySize;
      ImGui::BeginChild("##entries",ImVec2(std::min(display.x*.72f,540.f),std::min(display.y*.50f,330.f)));
      if (listing_.is_object()) {
        auto current = listing_.value("path", "");
        if (!current.empty()) ImGui::TextWrapped("%s",current.c_str());
        int id=0;
        for (auto key:{"quick_dirs","drives","entries"}) {
          const auto list = listing_.find(key);
          if (list==listing_.end() || !list->is_array()) continue;
          for (const auto &entry:*list) {
            if (!entry.is_object()) continue;
            const auto label = entry.value("label",entry.value("name",""));
            if (label.empty()) continue;
            auto path = entry.value("path","");
            const bool root=!path.empty();
            if (!root) {
              if (current.empty() || label=="." || label==".." || label.find_first_of("/\\")!=std::string::npos) continue;
              path = current;
              if (path.back()!='/' && path.back()!='\\') path += current.find('\\')!=std::string::npos ? '\\' : '/';
              path += label;
            }
            const bool folder = root || entry.value("is_dir",false);
            ImGui::PushID(id++);
            if (!root) {
              if (ImGui::SmallButton(::vv::ui::receive())) request(path,true,folder);
              ImGui::SameLine();
            }
            if (folder) {
              if (ImGui::SmallButton(::vv::ui::open())) request(path);
              ImGui::SameLine();
            }
            ImGui::TextUnformatted(label.c_str());
            ImGui::PopID();
          }
        }
      }
      ImGui::EndChild();
      ImGui::EndDisabled();
      if (!status_.empty()) ImGui::TextWrapped("%s",status_.c_str());
      ImGui::TextDisabled(::vv::ui::drop_files());
      if (ImGui::Button(::vv::ui::close())) ImGui::CloseCurrentPopup();
      ImGui::EndPopup();
    }
  };
}
#endif
