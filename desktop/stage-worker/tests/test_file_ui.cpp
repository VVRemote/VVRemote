#include "file_picker_rules.h"
#include <cstdio>

#if defined(__APPLE__) || defined(__linux__)
  #define VIBE_HAS_SDL2 1
  #include "stage_file_picker.h"
  #include "win32_file_transfer_toast.h"

// No display, network connection or file access. Keep callbacks alive across
// reset to exercise a delayed return from a canceled native dialog.
namespace vibe::file_ui {
  Selection pending;
  bool requested_folder, canceled;
  std::vector<Completion> notices;
  bool choose_paths(const Selection &request, bool folder) {
    pending = request;
    requested_folder = folder;
    return true;
  }
  void cancel_selection(const Selection &request) { canceled = request == pending; }
  void show_completion(std::string title, std::string name) {
    notices.push_back({std::move(title), std::move(name)});
  }
}
#endif

#define CHECK(expr) do { if (!(expr)) { std::fprintf(stderr, "file UI check failed at %d\n",__LINE__); return 1; } } while (false)
int main() {
  using namespace vibe::file_ui;
  for (const auto *path : {"/", "/mnt/drive", "/Volumes/Work Files", "C:\\", "D:\\Docs"})
    CHECK(valid_remote_parent(path));
  for (const auto *path : {"", ".", "..", "C:", "offer:6", "//share", "/mnt/../sys", "D:\\x\\.."})
    CHECK(!valid_remote_parent(path));
  for (const auto *name : {"", ".", "..", " ", "a/b", "D:", "a\\b", "a\n", ".vsp_part_x"})
    CHECK(!valid_folder_name(name));
  CHECK(valid_folder_name("项目 1"));
  vv::ui::set_language("en");
  CHECK(capacity_label(0, 0).empty() && capacity_label(4097, 4096).empty());
  CHECK(capacity_label(0, 1ULL << 40) == "0 B free of 1.0 TB");
  CHECK(!transfer_notice("bad json"));
  CHECK(!transfer_notice(R"({"kind":2,"title":[]})"));
  CHECK(!transfer_notice(R"({"kind":1})"));
  CHECK(!transfer_notice(R"({"kind":4})"));
  CHECK(!transfer_notice(R"({"kind":2,"total_files":4294967298})"));
  const auto failed = transfer_notice(R"({"kind":3,"title":"folder/report","saved_path":"/local/private"})");
  CHECK(failed && failed->heading == "Transfer canceled or interrupted" && failed->filename == "report");
  const auto batch = transfer_notice(R"({"kind":2,"total_files":12,"is_folder":true,"title":"docs"})");
  CHECK(batch && batch->heading == "Folder received (12 files)" && batch->filename == "docs");
  const auto file = transfer_notice(R"({"kind":2,"title":"wrong","saved_path":"/tmp/Test\nfile"})");
  CHECK(file && file->heading == "File received" && file->filename == "Test file");
  vv::ui::set_language("zh-CN");
  const auto folder = transfer_notice(R"({"kind":2,"is_folder":true,"title":"照片"})");
  CHECK(folder && folder->heading == "文件夹接收完成" && folder->filename == "照片");
  CHECK(capacity_label(1024, 4096) == "可用 1.0 KB，共 4.0 KB");
#if defined(__APPLE__) || defined(__linux__)
  vibe::host_daemon::Win32FileTransferToast quiet(false), toast;
  quiet.notify_from_json(R"({"kind":2})");
  toast.notify_from_json(R"({"kind":1})");
  CHECK(notices.empty());
  toast.notify_from_json(R"({"kind":2,"saved_path":"/tmp/ok"})");
  CHECK(notices.size() == 1 && notices.back().filename == "ok");
  toast.notify_from_json(R"({"kind":3,"title":"example","saved_path":"/private/path"})");
  CHECK(notices.size() == 2 && notices.back().heading == vv::ui::file_interrupted());
  CHECK(notices.back().filename == "example");
  toast.publish({.kind = 3, .title = "two"});
  CHECK(notices.size() == 3 && notices.back().filename == "two");
  toast.shutdown();
  toast.notify_from_json(R"({"kind":3})");
  CHECK(notices.size() == 3);
  vibe::stage::StageFilePicker picker;
  CHECK(picker.open(false) && !requested_folder && !picker.open(true));
  auto old = pending;
  CHECK(picker.busy() && picker.take().empty());
  picker.reset();
  CHECK(canceled && !picker.busy() && picker.open(true) && requested_folder);
  old->set_value({"/tmp/stale"});
  CHECK(picker.take().empty() && picker.busy());
  pending->set_value({"/tmp/新文件夹"});
  CHECK(picker.take() == Paths{"/tmp/新文件夹"} && !picker.busy());
  CHECK(picker.open(false));
  pending->set_value({});
  CHECK(picker.take().empty() && !picker.busy());
#endif
  return 0;
}
