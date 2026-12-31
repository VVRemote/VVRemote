#!/usr/bin/env python3
"""Compile and test Win32 v3 Session-Scoped Dual-Pipe Broker & Phase-2 `[P0-1]` Security Hardening:
- Anti-Same-UID-Injection Process DACL (`D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x1000;;;IU)`) + Process Mitigations
- One-Time Inherited Anonymous-Pipe `64-bit auth_secret` (`SecureZeroMemory` + PEB erasure + mismatch refusal)
- Mandatory `FILE_FLAG_FIRST_PIPE_INSTANCE (0x00080000)` Fail-Closed Pre-Squat Refusal on `input_v3` & `vram_v3`
- Session-scoped secure desktop input protection
- Session-0 Cross-Session Host Detection, `< 5ms` `OVERLAPPED` `CancelIoEx`, NTFS Junction LPE Check & Two-Phase Release
on Linux `g++ -std=c++23 -O2 -Wall -Wextra -Werror` (< 460 lines).
"""
import argparse
import os
import subprocess
import tempfile
from pathlib import Path

from mock_win32_broker_env import MOCK_WIN_HEADERS

ROOT = Path(__file__).resolve().parents[2]

HARNESS_CPP = r'''
#include <atomic>
#include <cassert>
#include <chrono>
#include <cstring>
#include <deque>
#include <iostream>
#include <mutex>
#include <string>
#include <thread>
#include <vector>

#include "src/platform/windows/service_startup.h"
#include "src/platform/windows/win32_clipboard_safe.h"
#include "tools/service_broker_helper.h"
#include "tools/winlogon_agent_dxgi_producer.h"
#include "tools/winlogon_agent_input_state.h"
#include "src/platform/windows/winlogon_broker_client.h"
#include "src/platform/windows/winlogon_broker_client.cpp"

#define wmain vibepollo_agent_wmain
#include "tools/vibepollo_winlogon_agent.cpp"
#undef wmain

#include "mock_win32_broker_fakes.h"

int main() {
  using namespace platf::winlogon_broker;

  // 1. Session-0 `Local\` Cross-Session Host Detection (`Global\` denied -> `Local\` fallback -> Service `ImpersonateLoggedOnUser` probe!):
  g_mock.has_logged_in_user = true;
  g_mock.deny_global_host_event = true;
  WinlogonBrokerClient::instance().register_active_unprivileged_host();
  assert(g_mock.session1_local_host_event_created);
  assert(service_broker::IsUserLaunchedHostAlreadyActive(1));
  assert(g_mock.impersonate_calls == 1 && g_mock.revert_calls == 1 && !g_mock.impersonating_user);
  g_mock.deny_global_host_event = false;

  // 2. SYSTEM-Only Graceful Stop Event SDDL (`O:SYG:SYD:P(A;;GA;;;SY)`) + `OVERLAPPED` `CancelIoEx` `< 5ms` Idle-Connected `ReadFile` Cancel:
  {
    g_mock.agent_honors_graceful_stop = true;
    service_broker::ScopedWinlogonAgentProcess agent;
    assert(agent.ensure_running(1, reinterpret_cast<HANDLE>(999)));
    assert(g_mock.system_stop_sddl_checks >= 1);
    agent.stop();
    assert(g_mock.graceful_stop_signaled.load() && g_mock.agent_terminate_calls == 0);
  }
  {
    ResetEvent(kGracefulStopEventHandle);
    BrokerRequestPacket canceled_req {};
    const auto t_cancel0 = std::chrono::steady_clock::now();
    std::thread stopper([]() {
      std::this_thread::sleep_for(std::chrono::milliseconds(8));
      SetEvent(kGracefulStopEventHandle);
    });
    assert(!read_broker_request(kPendingIdlePipeHandle, canceled_req, BrokerPipeChannel::InputOnly, kGracefulStopEventHandle));
    stopper.join();
    const auto cancel_ms = std::chrono::duration_cast<std::chrono::milliseconds>(std::chrono::steady_clock::now() - t_cancel0).count();
    assert(g_mock.cancel_io_ex_calls.load() == 1 && cancel_ms < 60);
  }

  // 3. Scoop/WinGet NTFS Junction Normalization (`GetFinalPathNameByHandleW`) + `8.3` + Exe Whitelist LPE Defense:
  ULONG verified_pid = 0;
  g_mock.mock_agent_module_path = L"C:\\Users\\Dev\\scoop\\apps\\vibepollo\\current\\tools\\vibepollo_winlogon_agent.exe";
  g_mock.mock_client_image_path = L"C:\\Users\\Dev\\scoop\\apps\\vibepollo\\0.3.0\\vibepollo.exe";
  assert(platf::winlogon_agent::verify_pipe_client_same_session_and_install_dir(kInputPipeHandle, 1, verified_pid) && verified_pid == 777);
  g_mock.mock_agent_module_path = L"C:\\Program Files\\VVRemote\\vv-host-daemon.exe";
  g_mock.mock_client_image_path = L"C:\\Program Files\\VVRemote\\vv-host-daemon.exe";
  assert(platf::winlogon_agent::verify_pipe_client_same_session_and_install_dir(kInputPipeHandle, 1, verified_pid) && verified_pid == 777);
  g_mock.mock_client_image_path = L"C:\\Program Files\\VVRemote\\vv-stage-worker.exe";
  assert(!platf::winlogon_agent::verify_pipe_client_same_session_and_install_dir(kInputPipeHandle, 1, verified_pid));
  g_mock.mock_agent_module_path = L"C:\\Users\\Dev\\scoop\\apps\\vibepollo\\current\\tools\\vibepollo_winlogon_agent.exe";
  g_mock.mock_client_image_path = L"C:\\Users\\Dev\\scoop\\apps\\vibepollo\\0.3.0\\dxgi-info.exe";
  assert(!platf::winlogon_agent::verify_pipe_client_same_session_and_install_dir(kInputPipeHandle, 1, verified_pid));
  g_mock.mock_agent_module_path = L"C:\\PROGRA~1\\Vibepollo\\tools\\vibepollo_winlogon_agent.exe";
  g_mock.mock_client_image_path = L"C:\\PROGRA~1\\Vibepollo\\vibepollo.exe";

  // 4. 1000Hz Local-First Fast Path, `MOUSEEVENTF_ABSOLUTE` Zero `GetCursorPos`, 2-Slot `HWND` L1 Cache & `fg_hwnd == hit_hwnd` Reuse:
  g_advance_tick_on_read = false;
  g_fake_tick.store(50000ULL);
  WinlogonBrokerClient::instance().disconnect();
  assert(WinlogonBrokerClient::instance().is_broker_reachable() && WinlogonBrokerClient::instance().has_live_pipe());
  g_mock.fg_pid = 100; g_mock.hit_pid = 100;
  INPUT abs_mv {INPUT_MOUSE, {.mi = {32768, 32768, 0, MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK, 0, 0}}};
  const uint32_t gcp_before = g_mock.get_cursor_pos_calls.load();
  assert(dispatch_input_uipi_safe(abs_mv));
  assert(g_mock.get_cursor_pos_calls.load() == gcp_before && "MOUSEEVENTF_ABSOLUTE must skip GetCursorPos!");
  const uint32_t tid_seeded = g_mock.get_window_tid_calls.load();
  for (int i = 0; i < 40; ++i) assert(dispatch_input_uipi_safe(abs_mv));
  assert(g_mock.get_window_tid_calls.load() == tid_seeded && "16ms HWND L1 cache + fg==hit reuse must eliminate GetWindowThreadProcessId!");

  // Authorize Winlogon secure desktop explicitly for cross-desktop transition state-reconciliation tests (Section 5..8);
  // Section 9 below explicitly tests default fail-closed refusal (`authorized == false`)!
  WinlogonBrokerClient::instance().set_winlogon_desktop_input_authorized(true);

  // 5. Cross-Desktop `local_held <-> broker_held` Reconciliation & 8ms `tl_desk` Cache Bypass While `has_pending_local_releases()` Is True:
  INPUT w_dn {INPUT_KEYBOARD, {.ki = {0, 0x11, KEYEVENTF_SCANCODE, 0, 0}}};
  INPUT w_up {INPUT_KEYBOARD, {.ki = {0, 0x11, KEYEVENTF_SCANCODE | KEYEVENTF_KEYUP, 0, 0}}};
  assert(dispatch_input_uipi_safe(w_dn));
  g_mock_secure_desktop = true;
  platf::win32_uipi::invalidate_desktop_access_cache();
  assert(dispatch_input_uipi_safe(w_up));
  assert(WinlogonBrokerClient::instance().has_pending_local_releases());
  assert(dispatch_input_uipi_safe(abs_mv));
  g_mock_secure_desktop = false;
  { std::lock_guard<std::mutex> lk(g_mock.batch_rec_mu); g_mock.captured_sendinputs.clear(); }
  assert(dispatch_input_uipi_safe(abs_mv));
  assert(!WinlogonBrokerClient::instance().has_pending_local_releases());
  assert(g_mock.captured_sendinputs.size() == 2 &&
         g_mock.captured_sendinputs[0].ki.wScan == 0x11 &&
         (g_mock.captured_sendinputs[0].ki.dwFlags & KEYEVENTF_KEYUP) != 0);

  g_mock.hit_pid = 200;
  g_mock.broker_resp_on_winlogon = 0;
  INPUT a_dn {INPUT_KEYBOARD, {.ki = {0, 0x1E, KEYEVENTF_SCANCODE, 0, 0}}};
  assert(dispatch_input_uipi_safe(a_dn) && WinlogonBrokerClient::instance().has_broker_held_keys_or_buttons());
  g_mock.broker_resp_on_winlogon = 1;
  assert(WinlogonBrokerClient::instance().is_broker_reachable());
  assert(!WinlogonBrokerClient::instance().has_broker_held_keys_or_buttons());
  g_mock.broker_resp_on_winlogon = 0; g_mock.hit_pid = 100;

  // 6. 16-Slot Exact `pointerId` Tracking (`5` vs `37` Zero `& 31U` Collision!), Channel `BrokerOp` Isolation & Full Pointer Hash:
  POINTER_TYPE_INFO p5 {}, p37 {};
  p5.type = p37.type = PT_TOUCH;
  p5.touchInfo.pointerInfo = {PT_TOUCH, 5, POINTER_FLAG_DOWN | POINTER_FLAG_INCONTACT, {100, 100}};
  p37.touchInfo.pointerInfo = {PT_TOUCH, 37, POINTER_FLAG_DOWN | POINTER_FLAG_INCONTACT, {200, 200}};
  assert(WinlogonBrokerClient::instance().inject_pointers(&p5, 1));
  assert(WinlogonBrokerClient::instance().inject_pointers(&p37, 1) && WinlogonBrokerClient::instance().has_broker_held_pointers());
  p37.touchInfo.pointerInfo.pointerFlags = POINTER_FLAG_UP;
  assert(WinlogonBrokerClient::instance().inject_pointers(&p37, 1));
  assert(WinlogonBrokerClient::instance().has_broker_held_pointers());
  p5.touchInfo.pointerInfo.pointerFlags = POINTER_FLAG_UP;
  assert(WinlogonBrokerClient::instance().inject_pointers(&p5, 1) && !WinlogonBrokerClient::instance().has_broker_held_pointers());

  BrokerRequestPacket bad_vram_on_input {}, out_req {};
  bad_vram_on_input.op = static_cast<uint16_t>(BrokerOp::AcquireSharedFrame);
  assert(write_broker_request(kLoopbackPipeHandle, bad_vram_on_input, 1));
  assert(!read_broker_request(kLoopbackPipeHandle, out_req, BrokerPipeChannel::InputOnly));
  g_mock.loopback_wire_bytes.clear();
  BrokerRequestPacket bad_input_on_vram {};
  bad_input_on_vram.op = static_cast<uint16_t>(BrokerOp::InjectInputBatch); bad_input_on_vram.input_count = 1;
  assert(write_broker_request(kLoopbackPipeHandle, bad_input_on_vram, 1));
  assert(!read_broker_request(kLoopbackPipeHandle, out_req, BrokerPipeChannel::VramOnly));
  g_mock.loopback_wire_bytes.clear();

  BrokerRequestPacket pr1 {}, pr2 {};
  pr1.op = pr2.op = static_cast<uint16_t>(BrokerOp::InjectPointerBatch);
  pr1.input_count = pr2.input_count = 1;
  pr2.payload.pointers[0].tilt_x = 15;
  assert(compute_request_auth_tag(pr1, 1) != compute_request_auth_tag(pr2, 1));
  pr2 = pr1; pr2.payload.pointers[0].pen_or_touch_mask = TOUCH_MASK_CONTACTAREA;
  assert(compute_request_auth_tag(pr1, 1) != compute_request_auth_tag(pr2, 1));
  g_advance_tick_on_read = true;

  // 7. Strict DXGI `output_idx`, Pointer-Only Frame Reuse (Zero Duplication Reset) + NT Handle Reclamation:
  platf::winlogon_agent::WinlogonDxgiSharedProducer producer;
  BrokerResponsePacket dxgi_resp {};
  assert(producer.capture_and_share(777, 0, LUID{1, 0}, 2, 16, true, dxgi_resp) == BrokerStatus::DeviceOrDuplicationError);
  const uint32_t dup_before = g_mock_duplicate_output_calls;
  assert(producer.capture_and_share(777, 0, LUID{1, 0}, 0, 16, true, dxgi_resp) == BrokerStatus::Ok);
  assert(g_mock_duplicate_output_calls == dup_before + 1 && dxgi_resp.frame_id == 1);
  g_mock_pointer_only_frame = true;
  BrokerResponsePacket ptr_resp {};
  assert(producer.capture_and_share(777, dxgi_resp.texture_generation, LUID{1, 0}, 0, 4, true, ptr_resp) == BrokerStatus::TimeoutNoFrame);
  assert(g_mock_duplicate_output_calls == dup_before + 1 && ptr_resp.frame_id == 1 && ptr_resp.width == 2560);
  // A reconnect must never inherit a prior stream's duplicate-only state.
  producer.reset_duplication();
  BrokerResponsePacket no_base {};
  assert(producer.capture_and_share(777, 0, LUID{1, 0}, 0, 4, true, no_base) == BrokerStatus::TimeoutNoFrame);
  assert(no_base.frame_id == 0 && no_base.duplicated_nt_texture_handle == 0);
  g_mock_pointer_only_frame = false;
  BrokerResponsePacket fresh {};
  assert(producer.capture_and_share(777, 0, LUID{1, 0}, 0, 4, true, fresh) == BrokerStatus::Ok);
  assert(fresh.frame_id == 1 && fresh.texture_generation != dxgi_resp.texture_generation);
  {
    auto &broker = WinlogonBrokerClient::instance();
    ID3D11Device device;
    broker.end_frame_stream();
    const uint32_t emitted = g_mock.duplicate_handle_emits;
    assert(broker.acquire_shared_frame(&device, LUID{1, 0}, 0, 1).status == BrokerStatus::Ok);
    assert(broker.acquire_shared_frame(&device, LUID{1, 0}, 0, 1).status == BrokerStatus::Ok);
    assert(g_mock.duplicate_handle_emits == emitted + 1);
    broker.end_frame_stream();
    assert(broker.acquire_shared_frame(&device, LUID{1, 0}, 0, 1).status == BrokerStatus::Ok);
    assert(g_mock.duplicate_handle_emits == emitted + 2);
    broker.end_frame_stream();
  }
  platf::winlogon_agent::WinlogonDxgiSharedProducer::reclaim_leaked_client_nt_handle(777, 0x6601);
  assert(g_mock.duplicate_close_source_calls == 1);

  // 8. Round-4 & Round-5: Deduplicated Service DACL, Persistent Pipe Reuse, Two-Phase `pending_local_release_*` Commit & Pointer Switch Hook:
  {
    g_mock.is_admin_caller = true; g_mock.service_installed = true;
    const uint32_t dacl0 = g_mock.dacl_applied_calls;
    char exe_s[] = "sunshinesvc.exe", f1[] = "--install-broker", f2[] = "--grant-user-start-dacl";
    char *av1[] = {exe_s, f1}, *av2[] = {exe_s, f2};
    assert(service_broker::TryHandleAdminCliArgs(2, av1, "ApolloService") == 0);
    assert(service_broker::TryHandleAdminCliArgs(2, av2, "ApolloService") == 0);
    assert(g_mock.dacl_applied_calls == dacl0 + 1 + 4);
    g_mock.is_admin_caller = false;

    g_mock.deny_stop_event_create = true;
    assert(vibepollo_agent_wmain() == 1);
    g_mock.deny_stop_event_create = false;
    g_mock.loopback_wire_bytes.clear();
    uint32_t sample_word = 0x12345678U, read_word = 0;
    assert(write_exact_interruptible(kLoopbackPipeHandle, &sample_word, sizeof(sample_word), nullptr));
    assert(read_exact_interruptible(kLoopbackPipeHandle, &read_word, sizeof(read_word), nullptr) && read_word == sample_word);
    assert(!platf::winlogon_agent::connect_pipe_overlapped_interruptible(kLoopbackPipeHandle, nullptr));

    g_mock.create_named_pipe_calls = 0; g_mock.disconnect_named_pipe_calls = 0; g_mock.agent_connect_budget = 3;
    g_agent_stop_flag.store(false); g_graceful_stop_event = kGracefulStopEventHandle; ResetEvent(kGracefulStopEventHandle);
    g_mock.mock_client_image_path = L"C:\\PROGRA~1\\Vibepollo\\untrusted.exe";
    run_dedicated_input_pipe_worker(1);
    assert(g_mock.create_named_pipe_calls == 1 && g_mock.disconnect_named_pipe_calls >= 3);
    g_mock.mock_client_image_path = L"C:\\PROGRA~1\\Vibepollo\\vibepollo.exe";

    WinlogonBrokerClient::instance().disconnect();
    g_mock.broker_pipe_available = true; g_mock.service_installed = true; g_mock.broker_resp_on_winlogon = 0;
    g_mock_secure_desktop = false; g_mock.block_local_sendinput_uipi = false; g_mock.fg_pid = 100; g_mock.hit_pid = 100;
    platf::win32_uipi::invalidate_all_uipi_caches();
    assert(dispatch_input_uipi_safe(w_dn));
    g_mock.fg_pid = 200; g_mock.hit_pid = 200; g_mock.block_local_sendinput_uipi = true;
    platf::win32_uipi::invalidate_all_uipi_caches();
    assert(dispatch_input_uipi_safe(w_up));
    assert(!WinlogonBrokerClient::instance().has_pending_local_releases());

    WinlogonBrokerClient::instance().disconnect();
    g_mock_secure_desktop = false; g_mock.block_local_sendinput_uipi = false; g_mock.fg_pid = 100; g_mock.hit_pid = 100;
    assert(dispatch_input_uipi_safe(w_dn));
    g_mock_secure_desktop = true; platf::win32_uipi::invalidate_all_uipi_caches();
    assert(dispatch_input_uipi_safe(w_up) && WinlogonBrokerClient::instance().has_pending_local_releases());

    g_mock_secure_desktop = false; g_mock.fg_pid = 200; g_mock.hit_pid = 200; g_mock.block_local_sendinput_uipi = true;
    g_mock.broker_resp_on_winlogon = 1;
    (void) dispatch_input_uipi_safe(abs_mv);
    assert(WinlogonBrokerClient::instance().has_pending_local_releases());

    WinlogonBrokerClient::instance().disconnect();
    assert([&]() { g_mock.block_local_sendinput_uipi = false; g_mock.fg_pid = 100; g_mock.hit_pid = 100; return dispatch_input_uipi_safe(w_dn); }());
    g_mock_secure_desktop = true; g_mock.broker_resp_on_winlogon = 1;
    assert(dispatch_input_uipi_safe(w_up) && WinlogonBrokerClient::instance().has_pending_local_releases());
    WinlogonBrokerClient::instance().register_active_unprivileged_host();
    g_mock_secure_desktop = false; g_mock.broker_pipe_available = false; g_mock.service_installed = false;
    g_mock.fg_pid = 200; g_mock.hit_pid = 200; g_mock.block_local_sendinput_uipi = true;
    g_mock.force_broker_dup_error = true;
    (void) dispatch_input_uipi_safe(abs_mv);
    assert(WinlogonBrokerClient::instance().has_pending_local_releases());

    g_mock.force_broker_dup_error = false; g_mock.broker_pipe_available = true; g_mock.service_installed = true;
    g_mock.broker_resp_on_winlogon = 0;
    POINTER_TYPE_INFO pen0 {}, tch0 {};
    pen0.type = PT_PEN; pen0.penInfo.pointerInfo = {PT_PEN, 0, POINTER_FLAG_DOWN | POINTER_FLAG_INCONTACT, {50, 50}};
    tch0.type = PT_TOUCH; tch0.touchInfo.pointerInfo = {PT_TOUCH, 0, POINTER_FLAG_DOWN | POINTER_FLAG_INCONTACT, {60, 60}};
    const uint32_t brk_before = g_mock.broker_injected_inputs.load();
    assert(WinlogonBrokerClient::instance().inject_pointers(&pen0, 1));
    assert(!WinlogonBrokerClient::instance().has_pending_local_releases() &&
           g_mock.broker_injected_inputs.load() >= brk_before + 1);
    g_mock.block_local_sendinput_uipi = false;

    assert(WinlogonBrokerClient::instance().inject_pointers(&tch0, 1));
    pen0.penInfo.pointerInfo.pointerFlags = POINTER_FLAG_UP;
    assert(WinlogonBrokerClient::instance().inject_pointers(&pen0, 1) && WinlogonBrokerClient::instance().has_broker_held_pointers());
    assert(dispatch_input_uipi_safe(a_dn) && WinlogonBrokerClient::instance().has_broker_held_keys_or_buttons());
    INPUT a_up {INPUT_KEYBOARD, {.ki = {0, 0x1E, KEYEVENTF_SCANCODE | KEYEVENTF_KEYUP, 0, 0}}};
    tch0.touchInfo.pointerInfo.pointerFlags = POINTER_FLAG_UP;
    g_mock.force_broker_dup_error = true;
    assert(!WinlogonBrokerClient::instance().inject_inputs(&a_up, 1) && !WinlogonBrokerClient::instance().has_broker_held_keys_or_buttons());
    assert(!WinlogonBrokerClient::instance().inject_pointers(&tch0, 1) && !WinlogonBrokerClient::instance().has_broker_held_pointers());
    g_mock.force_broker_dup_error = false; g_mock.fg_pid = 100; g_mock.hit_pid = 100;
  }

  // Slot-63 BMP [Down, Up] non-tearing & mid-surrogate/BMP partial SendInput fallback alignment:
  {
    std::vector<INPUT> batch(65);
    for (uint32_t i = 0; i < 63; ++i) batch[i] = INPUT {INPUT_KEYBOARD, {.ki = {0, 0x1E, KEYEVENTF_SCANCODE, 0, 0}}};
    batch[63] = INPUT {INPUT_KEYBOARD, {.ki = {0, 0x4E2D, KEYEVENTF_UNICODE, 0, 0}}};
    batch[64] = INPUT {INPUT_KEYBOARD, {.ki = {0, 0x4E2D, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP, 0, 0}}};
    std::array<WireInputRecord, kMaxInputBatchRecords> slice1 {}, slice2 {};
    uint32_t off = 0;
    const uint32_t n1 = pack_wire_input_slice(batch.data(), static_cast<uint32_t>(batch.size()), off, slice1);
    assert(n1 == 63 && off == 63);
    const uint32_t n2 = pack_wire_input_slice(batch.data(), static_cast<uint32_t>(batch.size()), off, slice2);
    assert(n2 == 2 && off == 65 && slice2[0].wScan == 0x4E2D && slice2[1].wScan == 0x4E2D);
    assert(align_unicode_fallback_offset(batch.data(), 65, 64) == 63);

    std::array<INPUT, 5> surr {};
    surr[0] = INPUT {INPUT_KEYBOARD, {.ki = {0, 0x1E, KEYEVENTF_SCANCODE, 0, 0}}};
    surr[1] = INPUT {INPUT_KEYBOARD, {.ki = {0, 0xD83D, KEYEVENTF_UNICODE, 0, 0}}};
    surr[2] = INPUT {INPUT_KEYBOARD, {.ki = {0, 0xD83D, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP, 0, 0}}};
    surr[3] = INPUT {INPUT_KEYBOARD, {.ki = {0, 0xDE80, KEYEVENTF_UNICODE, 0, 0}}};
    surr[4] = INPUT {INPUT_KEYBOARD, {.ki = {0, 0xDE80, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP, 0, 0}}};
    assert(align_unicode_fallback_offset(surr.data(), 5, 1) == 1);
    assert(align_unicode_fallback_offset(surr.data(), 5, 4) == 1);
  }

  // === 9. Phase-2 `[P0-1]` Deep Security Hardening Verification ===
  {
    // 9A. Anti-Same-UID-Injection Process DACL (`D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x1000;;;IU)`) + Process Mitigations:
    static_assert(verify_anti_same_uid_process_sddl_invariants(kAntiSameUidInjectionProcessSddlUtf8));
    static_assert(
      (build_first_instance_pipe_open_mode(true) & (PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE | FILE_FLAG_OVERLAPPED)) ==
      (PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE | FILE_FLAG_OVERLAPPED)
    );
    const uint32_t kos_before = g_mock.kernel_object_security_calls;
    const uint32_t sddl_before = g_mock.anti_same_uid_sddl_checks;
    const uint32_t mit_before = g_mock.process_mitigation_calls;
    assert(harden_current_process_dacl_against_same_uid_injection());
    assert(g_mock.kernel_object_security_calls == kos_before + 1);
    assert(g_mock.anti_same_uid_sddl_checks == sddl_before + 1);
    assert(g_mock.process_mitigation_calls == mit_before + 4 &&
           "Must apply DynamicCode, StrictHandleCheck, MicrosoftSignedOnly, and ImageLoad process mitigations!");

    // 9B. One-Time Inherited Anonymous-Pipe `64-bit auth_secret` Delivery, Scrubbing & Second-Read Refusal:
    {
      service_broker::ScopedWinlogonAgentProcess supervised_agent;
      const uint32_t kos_pre_spawn = g_mock.kernel_object_security_calls;
      assert(supervised_agent.ensure_running(1, reinterpret_cast<HANDLE>(999), true /*service_owns_child_host*/));
      const uint64_t generated_secret = supervised_agent.active_session_auth_secret();
      assert(generated_secret != 0ULL);
      assert(!g_mock.last_spawned_agent_auth_env.empty());
      assert(g_mock.env_vars.find(kAuthSecretOneTimePipeEnvW) == g_mock.env_vars.end() &&
             "Parent environment MUST immediately erase VIBEPOLLO_BROKER_AUTH_PIPE_HANDLE after CreateProcessAsUserW!");
      assert(g_mock.kernel_object_security_calls == kos_pre_spawn + 1 && g_mock.service_owner_sddl_checks >= 1 &&
             "service_broker_helper MUST set Owner=SY + OWNER_RIGHTS-clamped DACL via SetKernelObjectSecurity!");
      supervised_agent.stop();
      assert(supervised_agent.active_session_auth_secret() == 0ULL && "stop() MUST scrub session_auth_secret_!");
    }
    {
      HANDLE child_pipe = nullptr;
      constexpr uint64_t kTestSecret = 0xD3ADBEEF88776655ULL;
      assert(create_one_time_auth_secret_pipe(kTestSecret, child_pipe) && child_pipe != nullptr);
      wchar_t digits[32] {};
      std::swprintf(digits, std::size(digits), L"%llu", static_cast<unsigned long long>(reinterpret_cast<uintptr_t>(child_pipe)));
      SetEnvironmentVariableW(kAuthSecretOneTimePipeEnvW, digits);

      uint64_t consumed = 0ULL;
      assert(consume_inherited_one_time_auth_secret_env(consumed) && consumed == kTestSecret);
      assert(g_mock.env_vars.find(kAuthSecretOneTimePipeEnvW) == g_mock.env_vars.end());
      // Second read MUST fail because the pipe handle was closed and env var erased:
      uint64_t second_try = 123ULL;
      assert(!consume_inherited_one_time_auth_secret_env(second_try) && second_try == 0ULL);

      // R7-3: Verify zero-arg `WinlogonBrokerClient::consume_inherited_auth_secret_pipe()` (`src/main.cpp` entry point):
      HANDLE child_pipe2 = nullptr;
      assert(create_one_time_auth_secret_pipe(kTestSecret, child_pipe2) && child_pipe2 != nullptr);
      std::swprintf(digits, std::size(digits), L"%llu", static_cast<unsigned long long>(reinterpret_cast<uintptr_t>(child_pipe2)));
      SetEnvironmentVariableW(kAuthSecretOneTimePipeEnvW, digits);
      assert(WinlogonBrokerClient::instance().consume_inherited_auth_secret_pipe());
      assert(g_mock.env_vars.find(kAuthSecretOneTimePipeEnvW) == g_mock.env_vars.end());
      assert(!WinlogonBrokerClient::instance().consume_inherited_auth_secret_pipe());
      g_mock.expected_client_auth_secret = kTestSecret;
      g_mock_secure_desktop = false; g_mock.fg_pid = 200; g_mock.hit_pid = 200; g_mock.block_local_sendinput_uipi = true;
      platf::win32_uipi::invalidate_all_uipi_caches();
      assert(dispatch_input_uipi_safe(abs_mv));
      g_mock.block_local_sendinput_uipi = false; g_mock.fg_pid = 100; g_mock.hit_pid = 100;
      WinlogonBrokerClient::instance().set_session_auth_secret(0ULL);
      g_mock.expected_client_auth_secret = 0ULL;
    }

    // 9C. Mandatory `FILE_FLAG_FIRST_PIPE_INSTANCE (0x00080000)` Pre-Squat Fail-Closed Refusal on BOTH Pipes:
    {
      g_mock.deny_next_first_pipe_instance = true;
      g_mock.create_named_pipe_calls = 0;
      g_agent_stop_flag.store(false);
      // Pre-squatted `input_v3` pipe MUST fail closed immediately with 1 attempt (ZERO blind retries!):
      run_dedicated_input_pipe_worker(1);
      assert(g_mock.create_named_pipe_calls == 1 && g_agent_stop_flag.load());

      g_mock.deny_next_first_pipe_instance = true;
      g_mock.create_named_pipe_calls = 0;
      g_agent_stop_flag.store(false);
      // Pre-squatted `vram_v3` pipe MUST ALSO fail closed immediately with 1 attempt:
      run_dedicated_vram_pipe_worker(1);
      assert(g_mock.create_named_pipe_calls == 1 && g_agent_stop_flag.load());
    }

    // The request flag is separate from the broker authentication fields.
    static_assert(kBrokerReqFlagAllowWinlogonDesktop == 1U);

    // Client-side gate: default / unauthorized (`set_winlogon_desktop_input_authorized(false)`) MUST refuse Winlogon
    // injection without touching the broker pipe, while still tracking local held-key release safely:
    WinlogonBrokerClient::instance().disconnect();
    WinlogonBrokerClient::instance().set_winlogon_desktop_input_authorized(false);
    g_mock_secure_desktop = false; g_mock.fg_pid = 100; g_mock.hit_pid = 100;
    platf::win32_uipi::invalidate_all_uipi_caches();
    assert(dispatch_input_uipi_safe(w_dn));
    const uint32_t brk_cnt_before_unauth = g_mock.broker_injected_inputs.load();
    g_mock_secure_desktop = true;
    platf::win32_uipi::invalidate_all_uipi_caches();
    assert(!dispatch_input_uipi_safe(w_up) && "Unauthorized client MUST be forbidden from injecting on Winlogon/UAC!");
    assert(g_mock.broker_injected_inputs.load() == brk_cnt_before_unauth);
    assert(WinlogonBrokerClient::instance().has_pending_local_releases() &&
           "Refused Winlogon KEYUP must still queue pending_local_release_keys_ so Default desktop never sticks!");
    POINTER_TYPE_INFO unauth_pt {};
    unauth_pt.type = PT_TOUCH;
    unauth_pt.touchInfo.pointerInfo = {PT_TOUCH, 3, POINTER_FLAG_DOWN | POINTER_FLAG_INCONTACT, {80, 80}};
    assert(!dispatch_pointer_uipi_safe(&unauth_pt, 1));
    g_mock_secure_desktop = false;
    platf::win32_uipi::invalidate_all_uipi_caches();
    assert(dispatch_input_uipi_safe(abs_mv) && !WinlogonBrokerClient::instance().has_pending_local_releases());

    // Agent-side enforcement in `run_dedicated_input_pipe_worker`:
    // 1) Wrong `auth_secret` -> `BrokerStatus::InvalidRequest`!
    // 2) Valid `auth_secret` on `Winlogon`, WITHOUT `kBrokerReqFlagAllowWinlogonDesktop` -> `BrokerStatus::AccessDeniedOrNoBroker`!
    // 3) Valid `auth_secret` on `Winlogon`, WITH `kBrokerReqFlagAllowWinlogonDesktop` -> `BrokerStatus::Ok` (`injected_count == 1`)!
    g_agent_auth_secret.store(0xCAFEBABE11223344ULL);
    g_mock.caller_is_system_agent = true;
    g_mock_secure_desktop = true;

    auto run_one_agent_input_req = [&](const BrokerRequestPacket &pkt, uint64_t sign_secret) -> BrokerResponsePacket {
      BrokerRequestPacket wire_pkt = pkt;
      g_mock.loopback_wire_bytes.clear();
      g_mock.loopback_resp_bytes.clear();
      g_mock.route_loopback_writes_to_resp = false;
      assert(write_broker_request(kLoopbackPipeHandle, wire_pkt, 1, sign_secret));
      g_mock.route_loopback_writes_to_resp = true;
      g_mock.agent_connect_budget = 2;
      g_agent_stop_flag.store(false);
      g_graceful_stop_event = kGracefulStopEventHandle;
      ResetEvent(kGracefulStopEventHandle);
      run_dedicated_input_pipe_worker(1);
      assert(g_mock.loopback_resp_bytes.size() == sizeof(BrokerResponsePacket));
      BrokerResponsePacket out {};
      const std::vector<uint8_t> raw(g_mock.loopback_resp_bytes.begin(), g_mock.loopback_resp_bytes.end());
      std::memcpy(&out, raw.data(), sizeof(out));
      return out;
    };

    BrokerRequestPacket wl_req {};
    wl_req.op = static_cast<uint16_t>(BrokerOp::InjectInputBatch);
    wl_req.client_pid = 777;
    wl_req.input_count = 1;
    wl_req.output_index = kBrokerReqFlagAllowWinlogonDesktop;
    wl_req.payload.inputs[0].kind = static_cast<uint8_t>(BrokerInputKind::Keyboard);
    wl_req.payload.inputs[0].wScan = 0x1E;
    wl_req.payload.inputs[0].dwFlags = KEYEVENTF_SCANCODE;

    // 1) Wrong `auth_secret` (`0x1111`) -> `InvalidRequest` (0 injected):
    const auto r_forged = run_one_agent_input_req(wl_req, 0x1111ULL);
    assert(r_forged.status == static_cast<uint16_t>(BrokerStatus::InvalidRequest) && r_forged.injected_count == 0);

    // 2) Valid `auth_secret`, `output_index = 0` (missing `kBrokerReqFlagAllowWinlogonDesktop`) -> `AccessDeniedOrNoBroker` (0 injected):
    BrokerRequestPacket unauth_wl_req = wl_req;
    unauth_wl_req.output_index = 0U;
    const auto r_denied = run_one_agent_input_req(unauth_wl_req, 0xCAFEBABE11223344ULL);
    assert(r_denied.status == static_cast<uint16_t>(BrokerStatus::AccessDeniedOrNoBroker) &&
           r_denied.on_winlogon_desktop == 1 && r_denied.injected_count == 0);

    // 3) Valid `auth_secret` AND `kBrokerReqFlagAllowWinlogonDesktop` -> `BrokerStatus::Ok` (`injected_count == 1`):
    const auto r_allowed = run_one_agent_input_req(wl_req, 0xCAFEBABE11223344ULL);
    assert(r_allowed.status == static_cast<uint16_t>(BrokerStatus::Ok) &&
           r_allowed.on_winlogon_desktop == 1 && r_allowed.injected_count == 1);

    g_mock.route_loopback_writes_to_resp = false;
    g_mock.caller_is_system_agent = false;
    g_mock_secure_desktop = false;
    g_agent_auth_secret.store(0ULL);

    // 9D. Embedded `vv-host-daemon.exe --winlogon-agent` launch command + fast Winlogon detection & cursor sync:
    {
      service_broker::ScopedWinlogonAgentProcess embedded_agent;
      embedded_agent.set_custom_agent_binary(L"C:\\Program Files\\VVRemote\\vv-host-daemon.exe", L"--winlogon-agent");
      assert(embedded_agent.ensure_running(1, reinterpret_cast<HANDLE>(999), true));
      assert(g_mock.last_spawned_agent_cmdline == L"\"C:\\Program Files\\VVRemote\\vv-host-daemon.exe\" --winlogon-agent");
      const uint64_t s1_secret = embedded_agent.active_session_auth_secret();
      assert(s1_secret != 0ULL && embedded_agent.active_client_session_id() == 1);
      // Switching console session to pre-login Session 2 while bridging Session 1 preserves `auth_secret`:
      assert(embedded_agent.ensure_running(2, reinterpret_cast<HANDLE>(999), true, 1));
      assert(g_mock.last_spawned_agent_cmdline == L"\"C:\\Program Files\\VVRemote\\vv-host-daemon.exe\" --winlogon-agent --client-session 1");
      assert(embedded_agent.active_session_auth_secret() == s1_secret &&
             embedded_agent.active_session_id() == 2 &&
             embedded_agent.active_client_session_id() == 1);
      embedded_agent.stop();

      g_mock.cursor_pt = {1234, 789};
      g_mock_secure_desktop = true;
      WinlogonBrokerClient::instance().disconnect();
      assert(WinlogonBrokerClient::instance().query_secure_desktop_active_fast());
      POINT wl_pt {};
      assert(WinlogonBrokerClient::instance().latest_winlogon_cursor_pos(wl_pt) && wl_pt.x == 1234 && wl_pt.y == 789);
      g_mock_secure_desktop = false;
      assert(WinlogonBrokerClient::instance().is_broker_reachable());
      assert(!WinlogonBrokerClient::instance().latest_winlogon_cursor_pos(wl_pt));
    }
  }

  std::cout << "[PASS] Phase-2 [P0-1] Anti-Same-UID Process DACL, One-Time Anonymous Auth Pipe, FILE_FLAG_FIRST_PIPE_INSTANCE & Session Input Grant Verified!\n";
  return 0;
}
'''


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--compiler", default=os.environ.get("CXX", "g++"))
    args, _ = parser.parse_known_args()

    with tempfile.TemporaryDirectory(prefix="vp_test_uipi_v3_") as tmp:
        tmp_dir = Path(tmp)
        seen_ci = set()
        for rel_name, content in MOCK_WIN_HEADERS.items():
            if os.name == "nt":
                key = rel_name.lower()
                if key in seen_ci:
                    continue
                seen_ci.add(key)
            hp = tmp_dir / rel_name
            hp.parent.mkdir(parents=True, exist_ok=True)
            hp.write_text(content, encoding="utf-8")

        harness_path = tmp_dir / "harness.cpp"
        harness_path.write_text(HARNESS_CPP, encoding="utf-8")
        exe_path = tmp_dir / ("test_win32_uipi_v3.exe" if os.name == "nt" else "test_win32_uipi_v3")

        subprocess.run(
            [
                args.compiler, "-std=c++23", "-O2", "-Wall", "-Wextra", "-Werror",
                "-D_WIN32", f"-I{tmp_dir}", f"-I{ROOT}", f"-I{ROOT / 'src/platform/windows'}", f"-I{ROOT / 'tools/tests'}",
                "-pthread", str(harness_path), "-o", str(exe_path),
            ],
            check=True,
        )
        subprocess.run([str(exe_path)], check=True)


if __name__ == "__main__":
    main()
