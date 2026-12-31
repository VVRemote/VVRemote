#include "host_display_diagnostics.h"
#include "host_media_debug.h"
#include <iostream>

#define CHECK(cond) do { if (!(cond)) { std::cerr << "Failed at line " << __LINE__ << '\n'; return 1; } } while (0)

int main() {
  using namespace vibe::host_daemon;
  const HostGpus gpus {{"gpu-a","Integrated",17},{"gpu-b","Discrete",26}};
  HostMediaDebug history;
  CHECK(history.diagnostics(gpus,"auto",false)["samples"].empty());
  MediaCounters e {};
  e.capture_adapter = 17;
  e.selected_adapter = 26;
  e.render_request = 1;
  e.gpu_input = true;
  e.encoder_adapter = 26;
  e.driver_failures = 3;
  e.source_changes = 4;
  e.virtual_display = true;
  e.directive_kbps = 12000;
  vibe::video::BudgetMetrics m {};
  m.idrs = 2;
  m.video_frames = 16;
  history.record(750,2300,"dxgi-d3d11","hevc_qsv",m,e,true);
  const auto debug = history.diagnostics(gpus,"gpu-b",false);
  CHECK(!debug.contains("system") && !debug.contains("gpus") && debug.at("active") == true);
  CHECK(debug.at("requested_gpu") == "Discrete" && debug.at("selected_gpu") == "Discrete");
  CHECK(debug.at("capture_gpu") == "Integrated" && debug.at("encoder") == "hevc_qsv");
  CHECK(debug.at("encoder_gpu") == "Discrete" && debug.at("render_request") == 1);
  const auto &sample = debug.at("samples")[0];
  CHECK(sample.at("source_changes") == 4 && sample.at("driver_failures") == 3 && sample.at("keyframes") == 2);
  CHECK(sample.at("directive_kbps") == 12000 && sample.at("virtual_display") == 1);
  CHECK(history.telemetry(true)["frames_encoded"] == 1 && history.telemetry(false)["keyframes"] == 0);
  history.record(70,100,"win32-gdi","hevc_nvenc",m,{},false);
  const auto full = history.diagnostics(gpus,"missing-key",true);
  CHECK(full.at("samples")[0].at("sample_id") > sample.at("sample_id"));
  CHECK(full.at("requested_gpu") == "unavailable" && full.at("capture_gpu") == "unknown");
  CHECK(full.contains("system") && full.at("gpus").size() == 2);
  CHECK(full.dump().find("gpu-a") == std::string::npos && full.dump().find("luid") == std::string::npos);
  history.stop();
  CHECK(history.diagnostics(gpus,"auto",false)["samples"].empty());
  CHECK(history.diagnostics(gpus,"auto",false)["capture_gpu"] == "unknown");
#if defined(_WIN32)
  DISPLAYCONFIG_PATH_INFO path {};
  path.sourceInfo.id = 22;
  path.targetInfo.targetAvailable = TRUE;
  path.targetInfo.outputTechnology = DISPLAYCONFIG_OUTPUT_TECHNOLOGY_HDMI;
  path.targetInfo.refreshRate = {60000, 1001};
  std::vector<DISPLAYCONFIG_MODE_INFO> modes(1);
  auto &mode = modes[0];
  mode.infoType = DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE;
  mode.id = path.sourceInfo.id;
  mode.sourceMode.width = 2560;
  mode.sourceMode.height = 1600;
  mode.sourceMode.position = {-2560, -120};
  const auto query = [](DISPLAYCONFIG_DEVICE_INFO_HEADER *h) -> LONG {
    if (h->type == DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME) {
      auto *t = reinterpret_cast<DISPLAYCONFIG_TARGET_DEVICE_NAME *>(h);
      wcscpy_s(t->monitorDevicePath, L"\\\\?\\DISPLAY#smkd1ce#NEVER-EXPORT");
      wcscpy_s(t->monitorFriendlyDeviceName, L"PRIVATE-NAME");
    } else {
      reinterpret_cast<display_diag::Scale *>(h)->offsets = {0, 1, 6};
    }
    return ERROR_SUCCESS;
  };
  const auto row = display_diag::screen(path, modes, query);
  CHECK(row.at("x") == -2560 && row.at("y") == -120 && row.at("primary") == false);
  CHECK(row.at("width") == 2560 && row.at("height") == 1600 && row.at("refresh_millihz") == 59940);
  CHECK(row.at("scale_percent") == 125 && row.at("sudovda") == true && row.at("virtual") == true);
  for (const auto &value : row) CHECK(value.is_number_integer() || value.is_boolean());
  path.sourceInfo.modeInfoIdx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
  path.targetInfo.refreshRate = {0, 0};
  const auto denied = display_diag::screen(path, modes, [](auto *) { return ERROR_ACCESS_DENIED; });
  CHECK(!denied.contains("width") && !denied.contains("scale_percent") && !denied.contains("refresh_millihz"));
  CHECK(!denied.contains("virtual") && !denied.contains("sudovda"));
  path.sourceInfo.modeInfoIdx = 0;
  path.sourceInfo.adapterId.HighPart++;
  CHECK(!display_diag::screen(path, modes, query).contains("width"));
  const auto snapshot = display_diagnostics();
  CHECK(snapshot.contains("host_cpu_us") && snapshot.at("logical_processors") > 0);
  CHECK(snapshot.contains("displays") != snapshot.contains("display_error"));
  for (const auto &[key, value] : snapshot.items()) {
    if (key != "displays") {
      CHECK(value.is_number_integer() || value.is_boolean());
      continue;
    }
    CHECK(value.is_array() && value.size() <= display_diag::max_displays);
    for (const auto &display : value)
      for (const auto &field : display) CHECK(field.is_number_integer() || field.is_boolean());
  }
#else
  CHECK(display_diagnostics().empty());
#endif
}
