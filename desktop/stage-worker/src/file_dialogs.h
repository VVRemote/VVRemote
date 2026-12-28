#pragma once
#include <future>
#include <memory>
#include <string>
#include <vector>

namespace vibe::file_ui {
  using Paths = std::vector<std::string>;
  using Selection = std::shared_ptr<std::promise<Paths>>;

  // Native callbacks only retain a result channel. They never own a VSP
  // handle and cannot enqueue an upload themselves.
  bool choose_paths(const Selection &selection, bool folder);
  void cancel_selection(const Selection &selection);
  void show_completion(std::string heading, std::string filename);
}  // namespace vibe::file_ui
