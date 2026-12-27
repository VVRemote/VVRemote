#pragma once
#if defined(VIBE_WITH_VSP_QUIC_FFI) && defined(VIBE_HAS_DEAR_IMGUI)
#include "ui_messages.h"
#include "src/vibe_quic/vibe_quic_ffi.h"
#include <imgui.h>
#include <nlohmann/json.hpp>
#include <algorithm>
#include <atomic>
#include <chrono>
#include <cstdio>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <memory>
#include <mutex>
#include <string>
#include <string_view>
#include <thread>
#include <vector>

namespace vibe::stage {
  // Directory enumeration, remote mkdir, and chunked resumable transfers never run on the present thread.
  class StageRemoteFiles {
    using Json = nlohmann::json;
    static constexpr std::size_t kChunkBytes = 256 * 1024;

    enum class StatusKind { None, Receiving, Uploading, ReadDirectory, CreatingFolder, AccessDenied, Cancelled, SavedTo };
    enum class JobKind { List, Download, Upload, Mkdir };

    struct Job {
      std::mutex lock;
      Json reply;
      std::string active_name;
      std::atomic<uint64_t> done_bytes {0};
      std::atomic<uint64_t> total_bytes {0};
      std::atomic<bool> cancel_requested {false};
      JobKind kind = JobKind::List;
      bool complete = false;
      bool cancelled = false;
    };

    std::shared_ptr<Job> pending_;
    Json listing_;
    StatusKind status_kind_ = StatusKind::None;
    std::string saved_path_;
    uint64_t client_ = 0;
    std::string save_dir_, last_folder_;
    ImVec2 position_ {}, extent_ {};
    bool positioned_ = false, restore_folder_ = false;
    char new_folder_buf_[128] {};

    static bool valid_folder_name(std::string_view name) {
      if (name.empty() || name == "." || name == "..") return false;
      for (unsigned char c : name) {
        if (c < 32 || c == '/' || c == '\\' || c == ':') return false;
      }
      return true;
    }

    static bool sanitize_rel_parts(std::string_view rel, std::vector<std::string> &parts) {
      parts.clear();
      if (rel.empty() || rel.front() == '/' || rel.front() == '\\') return false;
      std::size_t start = 0;
      while (start <= rel.size()) {
        std::size_t pos = rel.find_first_of("/\\", start);
        std::string_view seg = pos == std::string_view::npos ? rel.substr(start) : rel.substr(start, pos - start);
        if (seg.empty() || seg == "." || seg == ".." || seg.find(':') != std::string_view::npos ||
            seg.find('\0') != std::string_view::npos) {
          return false;
        }
        parts.emplace_back(seg);
        if (pos == std::string_view::npos) break;
        start = pos + 1;
      }
      return !parts.empty();
    }

    static std::filesystem::path unique_destination(const std::filesystem::path &dir, const std::string &name) {
      const std::string safe = name.empty() ? "download" : name;
      auto candidate = dir / std::filesystem::u8path(safe);
      std::error_code ec;
      if (!std::filesystem::exists(candidate, ec)) return candidate;
      const auto stem = candidate.stem().u8string();
      const auto ext = candidate.extension().u8string();
      for (int i = 1; i < 10000; ++i) {
        std::string next_name(reinterpret_cast<const char *>(stem.data()), stem.size());
        next_name += " (" + std::to_string(i) + ")";
        next_name.append(reinterpret_cast<const char *>(ext.data()), ext.size());
        auto next = dir / std::filesystem::u8path(next_name);
        if (!std::filesystem::exists(next, ec)) return next;
      }
      return candidate;
    }

    static bool download_one_file(
        uint64_t client, const std::string &remote_path, const std::filesystem::path &dest,
        const std::shared_ptr<Job> &job, uint64_t &batch_done, bool track_file_total
    ) {
      if (job->cancel_requested.load(std::memory_order_relaxed)) {
        job->cancelled = true;
        return false;
      }
      const std::string spec = Json{{"path", remote_path}, {"resume_offset", 0}}.dump();
      char *meta_ptr = nullptr;
      const int64_t sh = vibe_file_transfer_open(client, 1, 0, spec.c_str(), 0, nullptr, &meta_ptr);
      uint64_t file_total = 0;
      if (meta_ptr) {
        auto meta = Json::parse(meta_ptr, nullptr, false);
        vibe_free_string(meta_ptr);
        if (meta.is_object()) file_total = meta.value("total_bytes", uint64_t{0});
      }
      if (sh <= 0) return false;
      if (track_file_total) job->total_bytes.store(file_total, std::memory_order_relaxed);

      const uint64_t stream_handle = static_cast<uint64_t>(sh);
      auto part_path = dest;
      part_path += ".vvpart";
      std::error_code ec;
      std::filesystem::create_directories(dest.parent_path(), ec);
      std::ofstream out(part_path, std::ios::binary | std::ios::trunc);
      if (!out.is_open()) {
        if (char *p = vibe_file_transfer_end(stream_handle, 0, 0)) vibe_free_string(p);
        return false;
      }

      std::vector<uint8_t> buf(kChunkBytes);
      bool ok = true;
      while (true) {
        if (job->cancel_requested.load(std::memory_order_relaxed)) {
          if (char *p = vibe_file_transfer_end(stream_handle, 0, 0)) vibe_free_string(p);
          job->cancelled = true;
          ok = false;
          break;
        }
        const int64_t n = vibe_file_transfer_io(stream_handle, buf.data(), buf.size());
        if (n < 0) {
          if (char *p = vibe_file_transfer_end(stream_handle, 0, 0)) vibe_free_string(p);
          ok = false;
          break;
        }
        if (n == 0) break;
        out.write(reinterpret_cast<const char *>(buf.data()), static_cast<std::streamsize>(n));
        if (!out.good()) {
          if (char *p = vibe_file_transfer_end(stream_handle, 0, 0)) vibe_free_string(p);
          ok = false;
          break;
        }
        batch_done += static_cast<uint64_t>(n);
        job->done_bytes.store(batch_done, std::memory_order_relaxed);
      }
      out.close();
      if (!ok) {
        std::filesystem::remove(part_path, ec);
        return false;
      }
      char *end_ptr = vibe_file_transfer_end(stream_handle, 1, 0);
      if (!end_ptr) {
        std::filesystem::remove(part_path, ec);
        return false;
      }
      vibe_free_string(end_ptr);
      std::filesystem::rename(part_path, dest, ec);
      if (ec) {
        std::filesystem::remove(part_path, ec);
        return false;
      }
      return true;
    }

    static bool upload_one_file(
        uint64_t client, const std::filesystem::path &local_path, const std::string &base_dir,
        const std::string &rel_path, const std::shared_ptr<Job> &job, uint64_t &batch_done
    ) {
      std::error_code ec;
      const auto file_size = std::filesystem::file_size(local_path, ec);
      if (ec) return false;
      const std::string spec = Json{
        {"base_dir", base_dir},
        {"rel_path", rel_path},
      }.dump();
      char *meta_ptr = nullptr;
      const int64_t sh = vibe_file_transfer_open(
          client, 1, 1, spec.c_str(), static_cast<int64_t>(file_size), nullptr, &meta_ptr);
      uint64_t accepted_offset = 0;
      if (meta_ptr) {
        auto meta = Json::parse(meta_ptr, nullptr, false);
        vibe_free_string(meta_ptr);
        if (meta.is_object()) accepted_offset = meta.value("accepted_offset", uint64_t{0});
      }
      if (sh <= 0) return false;
      const uint64_t stream_handle = static_cast<uint64_t>(sh);

      std::ifstream in(local_path, std::ios::binary);
      if (!in.is_open()) {
        if (char *p = vibe_file_transfer_end(stream_handle, 0, 1)) vibe_free_string(p);
        return false;
      }
      if (accepted_offset > 0) {
        in.seekg(static_cast<std::streamoff>(accepted_offset));
        batch_done += accepted_offset;
        job->done_bytes.store(batch_done, std::memory_order_relaxed);
      }

      std::vector<uint8_t> buf(kChunkBytes);
      while (in.good()) {
        if (job->cancel_requested.load(std::memory_order_relaxed)) {
          // Pass delete_remote_part = 1 on user-initiated upload cancel.
          if (char *p = vibe_file_transfer_end(stream_handle, 0, 1)) vibe_free_string(p);
          job->cancelled = true;
          return false;
        }
        in.read(reinterpret_cast<char *>(buf.data()), static_cast<std::streamsize>(buf.size()));
        const auto got = in.gcount();
        if (got <= 0) break;
        const int64_t sent = vibe_file_transfer_io(stream_handle, buf.data(), static_cast<std::size_t>(got));
        if (sent < 0) {
          if (char *p = vibe_file_transfer_end(stream_handle, 0, 0)) vibe_free_string(p);
          return false;
        }
        batch_done += static_cast<uint64_t>(sent);
        job->done_bytes.store(batch_done, std::memory_order_relaxed);
      }
      char *saved_ptr = vibe_file_transfer_end(stream_handle, 1, 0);
      if (!saved_ptr) return false;
      vibe_free_string(saved_ptr);
      return true;
    }

    static std::string format_bytes(uint64_t bytes) {
      char out[48]{};
      if (bytes >= 1024ULL * 1024ULL) {
        std::snprintf(out, sizeof(out), "%.1f MB", static_cast<double>(bytes) / (1024.0 * 1024.0));
      } else if (bytes >= 1024ULL) {
        std::snprintf(out, sizeof(out), "%.1f KB", static_cast<double>(bytes) / 1024.0);
      } else {
        std::snprintf(out, sizeof(out), "%llu B", static_cast<unsigned long long>(bytes));
      }
      return out;
    }

    void reopen() {
      if (!pending_) {
        restore_folder_ = !last_folder_.empty();
        request_list(last_folder_);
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

    void request_list(std::string path) {
      if (pending_ || !client_) return;
      pending_ = std::make_shared<Job>();
      pending_->kind = JobKind::List;
      status_kind_ = StatusKind::ReadDirectory;
      saved_path_.clear();
      std::thread([job = pending_, client = client_, path = std::move(path)] {
        std::unique_ptr<char, decltype(&vibe_free_string)> raw(
            vibe_file_list_dir_json(client, 1, path.c_str()), &vibe_free_string);
        auto value = raw ? Json::parse(raw.get(), nullptr, false) : Json{};
        std::lock_guard guard(job->lock);
        job->reply = std::move(value);
        job->complete = true;
      }).detach();
    }

    void request_mkdir(std::string base_dir, std::string rel_dir) {
      if (pending_ || !client_ || base_dir.empty() || !valid_folder_name(rel_dir)) return;
      pending_ = std::make_shared<Job>();
      pending_->kind = JobKind::Mkdir;
      status_kind_ = StatusKind::CreatingFolder;
      saved_path_.clear();
      std::thread([job = pending_, client = client_, base = std::move(base_dir), rel = std::move(rel_dir)] {
        const int rc = vibe_file_mkdir(client, 1, base.c_str(), rel.c_str());
        std::lock_guard guard(job->lock);
        job->reply = Json{{"ok", rc == 0}};
        job->complete = true;
      }).detach();
    }

    void request_download(std::string path, bool folder) {
      if (pending_ || !client_) return;
      pending_ = std::make_shared<Job>();
      pending_->kind = JobKind::Download;
      status_kind_ = StatusKind::Receiving;
      saved_path_.clear();
      std::thread([job = pending_, client = client_, path = std::move(path), folder, dir = save_dir_] {
        Json result = Json{{"ok", false}};
        const auto base_dir = std::filesystem::u8path(dir);
        std::error_code ec;
        std::filesystem::create_directories(base_dir, ec);
        uint64_t batch_done = 0;

        if (!folder) {
          const auto slash = path.find_last_of("/\\");
          const std::string leaf = slash == std::string::npos ? path : path.substr(slash + 1);
          {
            std::lock_guard guard(job->lock);
            job->active_name = leaf;
          }
          const auto dest = unique_destination(base_dir, leaf);
          if (download_one_file(client, path, dest, job, batch_done, true)) {
            const auto u8 = dest.u8string();
            result = Json{{"ok", true}, {"saved", std::string(reinterpret_cast<const char *>(u8.data()), u8.size())}};
          }
        } else {
          std::unique_ptr<char, decltype(&vibe_free_string)> walk_raw(
              vibe_file_walk_dir_json(client, 1, path.c_str()), &vibe_free_string);
          auto walk = walk_raw ? Json::parse(walk_raw.get(), nullptr, false) : Json{};
          if (walk.is_object() && walk.value("ok", false)) {
            const std::string root_name = walk.value("root_name", std::string("folder"));
            job->total_bytes.store(walk.value("total_bytes", uint64_t{0}), std::memory_order_relaxed);
            const auto root_dest = unique_destination(base_dir, root_name);
            std::filesystem::create_directories(root_dest, ec);
            if (walk.contains("dirs") && walk["dirs"].is_array()) {
              for (const auto &d : walk["dirs"]) {
                if (!d.is_string()) continue;
                std::vector<std::string> parts;
                if (!sanitize_rel_parts(d.get<std::string>(), parts)) continue;
                auto sub = root_dest;
                for (std::size_t i = 1; i < parts.size(); ++i) sub /= std::filesystem::u8path(parts[i]);
                std::filesystem::create_directories(sub, ec);
              }
            }
            bool all_ok = true;
            if (walk.contains("files") && walk["files"].is_array()) {
              for (const auto &f : walk["files"]) {
                if (!f.is_object()) continue;
                const std::string rel = f.value("rel", "");
                const std::string rpath = f.value("path", "");
                std::vector<std::string> parts;
                if (!sanitize_rel_parts(rel, parts)) continue;
                auto dest = root_dest;
                for (std::size_t i = 1; i < parts.size(); ++i) dest /= std::filesystem::u8path(parts[i]);
                {
                  std::lock_guard guard(job->lock);
                  job->active_name = parts.back();
                }
                if (!download_one_file(client, rpath, dest, job, batch_done, false)) {
                  all_ok = false;
                  break;
                }
              }
            }
            if (all_ok) {
              const auto u8 = root_dest.u8string();
              result = Json{{"ok", true}, {"saved", std::string(reinterpret_cast<const char *>(u8.data()), u8.size())}};
            }
          }
        }
        std::lock_guard guard(job->lock);
        job->reply = std::move(result);
        job->complete = true;
      }).detach();
    }

    void take_ready() {
      if (!pending_) return;
      auto job = pending_;
      std::unique_lock guard(job->lock, std::try_to_lock);
      if (!guard || !job->complete) return;
      pending_.reset();
      auto &r = job->reply;
      const bool restore = restore_folder_;
      restore_folder_ = false;
      if (job->cancelled) {
        status_kind_ = StatusKind::Cancelled;
        saved_path_.clear();
        return;
      }
      if (!r.is_object() || r.value("ok", false) != true) {
        if (restore && job->kind == JobKind::List) {
          last_folder_.clear();
          listing_.clear();
          request_list("");
          return;
        }
        status_kind_ = StatusKind::AccessDenied;
        saved_path_.clear();
      } else if (job->kind == JobKind::Download) {
        status_kind_ = StatusKind::SavedTo;
        saved_path_ = r.value("saved", save_dir_);
      } else if (job->kind == JobKind::Mkdir) {
        status_kind_ = StatusKind::None;
        saved_path_.clear();
        request_list(last_folder_);
      } else if (job->kind == JobKind::Upload) {
        status_kind_ = StatusKind::None;
        saved_path_.clear();
        if (!last_folder_.empty()) request_list(last_folder_);
      } else {
        last_folder_ = r.value("path", "");
        listing_ = std::move(r);
        status_kind_ = StatusKind::None;
        saved_path_.clear();
      }
    }

    std::string render_status() const {
      switch (status_kind_) {
        case StatusKind::Receiving: return ::vv::ui::receiving();
        case StatusKind::Uploading: return ::vv::ui::uploading();
        case StatusKind::ReadDirectory: return ::vv::ui::read_directory();
        case StatusKind::CreatingFolder: return ::vv::ui::creating_folder();
        case StatusKind::AccessDenied: return ::vv::ui::access_denied();
        case StatusKind::Cancelled: return ::vv::ui::transfer_cancelled();
        case StatusKind::SavedTo: return std::string(::vv::ui::saved_to()) + saved_path_;
        case StatusKind::None: default: return {};
      }
    }

  public:
    void reset() {
      if (pending_) pending_->cancel_requested.store(true, std::memory_order_relaxed);
      pending_.reset();
      restore_folder_ = false;
      client_ = 0;
      listing_.clear();
      status_kind_ = StatusKind::None;
      saved_path_.clear();
      new_folder_buf_[0] = '\0';
    }

    void cancel_active_transfer() {
      if (pending_) pending_->cancel_requested.store(true, std::memory_order_relaxed);
    }

    bool start_upload(const std::string &local_path) {
      if (pending_ || !client_ || local_path.empty()) return false;
      const auto src = std::filesystem::u8path(local_path);
      std::error_code ec;
      const auto st = std::filesystem::symlink_status(src, ec);
      if (ec || std::filesystem::is_symlink(st) || !std::filesystem::is_regular_file(st)) return false;
      const auto size = std::filesystem::file_size(src, ec);
      if (ec) return false;
      const auto leaf_u8 = src.filename().u8string();
      const std::string leaf(reinterpret_cast<const char *>(leaf_u8.data()), leaf_u8.size());
      pending_ = std::make_shared<Job>();
      pending_->kind = JobKind::Upload;
      pending_->active_name = leaf;
      pending_->total_bytes.store(size, std::memory_order_relaxed);
      status_kind_ = StatusKind::Uploading;
      saved_path_.clear();
      std::thread([job = pending_, client = client_, src, base = last_folder_, leaf] {
        uint64_t done = 0;
        const bool ok = upload_one_file(client, src, base, leaf, job, done);
        std::lock_guard guard(job->lock);
        job->reply = Json{{"ok", ok}};
        job->complete = true;
      }).detach();
      return true;
    }

    void show(uint64_t client, const std::string &dir, float button_width = 0.f) {
      if (client_ != client) { reset(); client_ = client; save_dir_ = dir; }
      take_ready();
      if (ImGui::Button(::vv::ui::get_files(), {button_width, 0})) {
        ImGui::OpenPopup("###host_files");
        reopen();
      }
      if (!ImGui::IsPopupOpen("###host_files")) return;
      const auto display = ImGui::GetIO().DisplaySize;
      place(display);
      const std::string popup_id = std::string(::vv::ui::host_files()) + "###host_files";
      if (!ImGui::BeginPopup(popup_id.c_str(), ImGuiWindowFlags_NoMove)) return;
      extent_ = ImGui::GetWindowSize();
      ImGui::Button(::vv::ui::host_files(), ImVec2(-1, 0));
      if (ImGui::IsItemHovered() || ImGui::IsItemActive()) ImGui::SetMouseCursor(ImGuiMouseCursor_ResizeAll);
      if (ImGui::IsItemActive() && ImGui::IsMouseDragging(ImGuiMouseButton_Left)) {
        position_.x += ImGui::GetIO().MouseDelta.x;
        position_.y += ImGui::GetIO().MouseDelta.y;
      }
      const std::string current = listing_.is_object() ? listing_.value("path", "") : "";
      ImGui::BeginDisabled(bool(pending_));
      if (ImGui::SmallButton(::vv::ui::locations())) request_list("");
      ImGui::SameLine();
      if (ImGui::SmallButton(::vv::ui::parent_folder())) {
        request_list(listing_.is_object() ? listing_.value("parent", "") : "");
      }
      ImGui::SameLine();
      if (ImGui::SmallButton(::vv::ui::refresh())) reopen();
      if (!current.empty()) {
        ImGui::SameLine();
        if (ImGui::SmallButton(::vv::ui::new_folder())) {
          new_folder_buf_[0] = '\0';
          ImGui::OpenPopup("##mkdir_popup");
        }
      }
      if (ImGui::BeginPopup("##mkdir_popup")) {
        ImGui::SetNextItemWidth(220.f);
        const bool submitted = ImGui::InputTextWithHint(
            "##folder_name", ::vv::ui::folder_name(), new_folder_buf_, sizeof(new_folder_buf_),
            ImGuiInputTextFlags_EnterReturnsTrue);
        if (submitted || ImGui::Button(::vv::ui::create())) {
          std::string name(new_folder_buf_);
          if (valid_folder_name(name)) {
            request_mkdir(current, std::move(name));
            ImGui::CloseCurrentPopup();
          }
        }
        ImGui::SameLine();
        if (ImGui::Button(::vv::ui::cancel())) ImGui::CloseCurrentPopup();
        ImGui::EndPopup();
      }
      ImGui::BeginChild("##entries", ImVec2(std::min(display.x * .72f, 540.f), std::min(display.y * .50f, 330.f)));
      if (listing_.is_object()) {
        if (!current.empty()) ImGui::TextWrapped("%s", current.c_str());
        int id = 0;
        for (auto key : {"quick_dirs", "drives", "entries"}) {
          const auto list = listing_.find(key);
          if (list == listing_.end() || !list->is_array()) continue;
          for (const auto &entry : *list) {
            if (!entry.is_object()) continue;
            const auto label = entry.value("label", entry.value("name", ""));
            if (label.empty()) continue;
            auto path = entry.value("path", "");
            const bool root = !path.empty();
            if (!root) {
              if (current.empty() || label == "." || label == ".." || label.find_first_of("/\\") != std::string::npos) continue;
              path = current;
              if (path.back() != '/' && path.back() != '\\') path += current.find('\\') != std::string::npos ? '\\' : '/';
              path += label;
            }
            const bool folder = root || entry.value("is_dir", false);
            ImGui::PushID(id++);
            if (!root) {
              if (ImGui::SmallButton(::vv::ui::receive())) request_download(path, folder);
              ImGui::SameLine();
            }
            if (folder) {
              if (ImGui::SmallButton(::vv::ui::open())) request_list(path);
              ImGui::SameLine();
            }
            ImGui::TextUnformatted(label.c_str());
            ImGui::PopID();
          }
        }
      }
      ImGui::EndChild();
      ImGui::EndDisabled();

      if (pending_ && (pending_->kind == JobKind::Download || pending_->kind == JobKind::Upload)) {
        const uint64_t done = pending_->done_bytes.load(std::memory_order_relaxed);
        const uint64_t total = pending_->total_bytes.load(std::memory_order_relaxed);
        const float frac = total > 0 ? std::clamp(static_cast<float>(done) / static_cast<float>(total), 0.f, 1.f) : 0.f;
        const std::string overlay = total > 0 ? (format_bytes(done) + " / " + format_bytes(total)) : format_bytes(done);
        ImGui::ProgressBar(frac, ImVec2(-90.f, 0.f), overlay.c_str());
        ImGui::SameLine();
        if (ImGui::Button(::vv::ui::cancel(), ImVec2(-1.f, 0.f))) {
          cancel_active_transfer();
        }
      }

      const std::string status_text = render_status();
      if (!status_text.empty()) ImGui::TextWrapped("%s", status_text.c_str());
      ImGui::TextDisabled(::vv::ui::drop_files());
      if (ImGui::Button(::vv::ui::close())) ImGui::CloseCurrentPopup();
      ImGui::EndPopup();
    }
  };
}
#endif
