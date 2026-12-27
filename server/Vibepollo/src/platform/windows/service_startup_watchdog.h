/**
 * @file src/platform/windows/service_startup_watchdog.h
 * @brief Clean-room C++23 `8,000 ms` Startup Anti-Brick Watchdog & Dual-Ed25519
 *        (Online Release Key + Offline Cold Root Key) `.prev` Atomic Rollback State Machine (< 320 lines).
 *
 * Architectural & Security Invariants:
 *  - **Zero External Crypto DLL Dependency**: Delegates SHA-256 and RFC 8032 Ed25519 verification to
 *    header-only `vsp_crypto_sha256.h` and `vsp_crypto_ed25519.h` so `sunshinesvc.exe` verifies
 *    rollback manifests in Session 0 without linking OpenSSL or loading third-party DLLs.
 *  - **`8,000 ms` 2-Strike Health Window**: Tracks consecutive supervised host launches that crash or exit
 *    before surviving `kStartupHealthWindowMs = 8000` (`8 s`) or posting explicit health readiness.
 *    Any normal run surviving `>= 8,000 ms` (or stopped intentionally by the service) resets the strike counter.
 *  - **Dual-Key Split-Trust Verification**: Upon `kMaxConsecutiveFailedStarts = 2` consecutive `< 8s` crashes,
 *    rollback executes ONLY if `<exe>.prev` exists, its on-disk SHA-256 matches the manifest, `online_pubkey !=
 *    offline_cold_root_pubkey`, AND BOTH the online release signature and offline cold-root signature verify
 *    over `"vibepollo-rollback-v1\n<sha256_hex>\n<version_seq>"`.
 */
#pragma once

#include "../../vsp_crypto_ed25519.h"
#include "../../vsp_crypto_sha256.h"

#include <array>
#include <cstddef>
#include <cstdint>
#include <filesystem>
#include <fstream>
#include <span>
#include <string>
#include <string_view>

#ifdef _WIN32
  #ifndef WIN32_LEAN_AND_MEAN
    #define WIN32_LEAN_AND_MEAN
  #endif
  #include <windows.h>
#endif

namespace platf::startup_watchdog {

  namespace ed25519_cleanroom = vibe::crypto::ed25519;

  inline constexpr uint64_t kStartupHealthWindowMs = 8000ULL;
  inline constexpr uint32_t kMaxConsecutiveFailedStarts = 2U;
  inline constexpr std::string_view kRollbackDomainTag = "vibepollo-rollback-v1";

  /// Default compile-time Vibepollo Online Release Ed25519 public key (distinct from cold-root trust anchor).
  inline constexpr std::array<uint8_t, 32> kDefaultOnlineReleasePubkey = {
    0xd7,
    0x5a,
    0x98,
    0x01,
    0x82,
    0xb1,
    0x0a,
    0xb7,
    0xd5,
    0x4b,
    0xfe,
    0xd3,
    0xc9,
    0x64,
    0x07,
    0x3a,
    0x0e,
    0xe1,
    0x72,
    0xf3,
    0xda,
    0xa6,
    0x23,
    0x25,
    0xaf,
    0x02,
    0x1a,
    0x68,
    0xf7,
    0x07,
    0x51,
    0x1a,
  };

  /// Default compile-time Vibepollo Offline Cold-Root Ed25519 public key (air-gapped split-trust anchor).
  inline constexpr std::array<uint8_t, 32> kDefaultOfflineColdRootPubkey = {
    0x3d,
    0x40,
    0x17,
    0xc3,
    0xe8,
    0x43,
    0x89,
    0x5a,
    0x92,
    0xb7,
    0x0a,
    0xa7,
    0x4d,
    0x1b,
    0x7e,
    0xbc,
    0x9c,
    0x98,
    0x2ccf >> 8,
    0xcf,
    0xec,
    0x49,
    0x68,
    0xcc,
    0x0c,
    0xd5,
    0x5f,
    0x12,
    0xaf,
    0x46,
    0x60,
    0xc0,
  };
  static_assert(kDefaultOnlineReleasePubkey != kDefaultOfflineColdRootPubkey);

  struct DualSignedRollbackManifest {
    vibe::crypto::Sha256Digest prev_binary_sha256 {};
    uint64_t prev_version_seq = 0ULL;
    std::array<uint8_t, 64> online_release_sig {};
    std::array<uint8_t, 64> offline_cold_root_sig {};
  };

  [[nodiscard]] inline std::string build_canonical_rollback_signing_message(
    const vibe::crypto::Sha256Digest &prev_sha256,
    uint64_t prev_version_seq
  ) {
    return std::string(kRollbackDomainTag) + "\n" +
           vibe::crypto::encode_hex_lower(prev_sha256) + "\n" +
           std::to_string(prev_version_seq);
  }

  /**
   * @brief Verifies BOTH the online release Ed25519 signature AND the offline cold-root Ed25519
   *        signature over `manifest`, rejecting identical keys or mismatched `.prev` SHA-256 digests.
   */
  [[nodiscard]] inline bool verify_dual_ed25519_rollback_manifest(
    const DualSignedRollbackManifest &manifest,
    const vibe::crypto::Sha256Digest &actual_prev_binary_sha256,
    const std::array<uint8_t, 32> &online_release_pubkey,
    const std::array<uint8_t, 32> &offline_cold_root_pubkey
  ) noexcept {
    if (online_release_pubkey == offline_cold_root_pubkey) {
      return false;  // Split-trust invariant: online & cold-root keys MUST be distinct!
    }
    if (manifest.prev_binary_sha256 != actual_prev_binary_sha256) {
      return false;
    }
    const std::string canonical_msg =
      build_canonical_rollback_signing_message(manifest.prev_binary_sha256, manifest.prev_version_seq);
    const std::span<const uint8_t> msg_span(
      reinterpret_cast<const uint8_t *>(canonical_msg.data()),
      canonical_msg.size()
    );
    return ed25519_cleanroom::verify_ed25519(online_release_pubkey, manifest.online_release_sig, msg_span) &&
           ed25519_cleanroom::verify_ed25519(offline_cold_root_pubkey, manifest.offline_cold_root_sig, msg_span);
  }

  /// Parses a compact 4-line key=value `.prev.manifest` file (`sha256`, `version_seq`, `online_sig`, `cold_root_sig`).
  [[nodiscard]] inline bool parse_rollback_manifest_text(
    std::string_view text,
    DualSignedRollbackManifest &out_manifest
  ) noexcept {
    out_manifest = {};
    bool has_sha = false, has_ver = false, has_online = false, has_cold = false;
    std::size_t pos = 0;
    while (pos < text.size()) {
      const std::size_t eol = text.find('\n', pos);
      std::string_view line = (eol == std::string_view::npos) ? text.substr(pos) : text.substr(pos, eol - pos);
      pos = (eol == std::string_view::npos) ? text.size() : (eol + 1U);
      while (!line.empty() && (line.back() == '\r' || line.back() == ' ' || line.back() == '\t')) {
        line.remove_suffix(1);
      }
      while (!line.empty() && (line.front() == ' ' || line.front() == '\t')) {
        line.remove_prefix(1);
      }
      if (line.empty() || line.front() == '#') {
        continue;
      }
      const auto eq = line.find('=');
      if (eq == std::string_view::npos) {
        continue;
      }
      const auto k = line.substr(0, eq);
      const auto v = line.substr(eq + 1U);
      if (k == "sha256") {
        has_sha = vibe::crypto::decode_fixed_hex(v, out_manifest.prev_binary_sha256);
      } else if (k == "version_seq") {
        uint64_t val = 0;
        bool ok = !v.empty();
        for (char c : v) {
          if (c < '0' || c > '9') {
            ok = false;
            break;
          }
          val = val * 10ULL + static_cast<uint64_t>(c - '0');
        }
        if (ok) {
          out_manifest.prev_version_seq = val;
          has_ver = true;
        }
      } else if (k == "online_sig") {
        has_online = vibe::crypto::decode_fixed_hex(v, out_manifest.online_release_sig);
      } else if (k == "cold_root_sig") {
        has_cold = vibe::crypto::decode_fixed_hex(v, out_manifest.offline_cold_root_sig);
      }
    }
    return has_sha && has_ver && has_online && has_cold;
  }

  enum class RollbackDecision : uint8_t {
    NoneHealthyOrStopped = 0,
    StrikeRecordedBelowThreshold = 1,
    MissingBackupOrManifest = 2,
    RejectedInvalidSignatureOrDigest = 3,
    SwapIoFailed = 4,
    RolledBackToVerifiedPrev = 5,
  };

  /**
   * @brief Deterministic `8,000 ms` 2-strike startup anti-brick watchdog & atomic `.prev` rollback swapper.
   */
  class StartupRollbackWatchdog {
  public:
    StartupRollbackWatchdog() noexcept = default;

    StartupRollbackWatchdog(
      std::array<uint8_t, 32> online_release_pubkey,
      std::array<uint8_t, 32> offline_cold_root_pubkey
    ) noexcept:
        online_pubkey_(online_release_pubkey),
        cold_root_pubkey_(offline_cold_root_pubkey),
        keys_configured_(online_release_pubkey != offline_cold_root_pubkey) {}

    void configure_trust_anchors(
      const std::array<uint8_t, 32> &online_release_pubkey,
      const std::array<uint8_t, 32> &offline_cold_root_pubkey
    ) noexcept {
      online_pubkey_ = online_release_pubkey;
      cold_root_pubkey_ = offline_cold_root_pubkey;
      keys_configured_ = (online_release_pubkey != offline_cold_root_pubkey);
    }

    void on_process_spawned(uint64_t start_tick_ms) noexcept {
      last_start_tick_ms_ = start_tick_ms;
      current_run_healthy_ = false;
    }

    void on_health_confirmed() noexcept {
      current_run_healthy_ = true;
      consecutive_failed_starts_ = 0U;
    }

    [[nodiscard]] uint32_t consecutive_failed_starts() const noexcept {
      return consecutive_failed_starts_;
    }

    [[nodiscard]] uint32_t completed_rollbacks() const noexcept {
      return completed_rollbacks_;
    }

    /**
     * @brief Evaluates a supervised child exit and atomically swaps `<target_exe>.prev` into
     *        `<target_exe>` upon 2 consecutive `< 8,000 ms` crashes if dual-Ed25519 + SHA-256 pass.
     */
    RollbackDecision on_process_exited(
      uint64_t exit_tick_ms,
      bool self_exit,
      bool intentional_shutdown_exit,
      const std::filesystem::path &target_exe_path
    ) noexcept {
      if (!self_exit || intentional_shutdown_exit) {
        consecutive_failed_starts_ = 0U;
        return RollbackDecision::NoneHealthyOrStopped;
      }

      const uint64_t uptime_ms =
        (exit_tick_ms >= last_start_tick_ms_) ? (exit_tick_ms - last_start_tick_ms_) : 0ULL;
      if (current_run_healthy_ || uptime_ms >= kStartupHealthWindowMs) {
        consecutive_failed_starts_ = 0U;
        return RollbackDecision::NoneHealthyOrStopped;
      }

      ++consecutive_failed_starts_;
      if (consecutive_failed_starts_ < kMaxConsecutiveFailedStarts) {
        return RollbackDecision::StrikeRecordedBelowThreshold;
      }

      return try_execute_verified_rollback(target_exe_path);
    }

  private:
    static bool hash_file_sha256(const std::filesystem::path &p, vibe::crypto::Sha256Digest &out) noexcept {
      try {
        std::ifstream ifs(p, std::ios::binary);
        if (!ifs) {
          return false;
        }
        vibe::crypto::Sha256Hasher hasher;
        std::array<char, 8192> chunk {};
        while (ifs) {
          ifs.read(chunk.data(), static_cast<std::streamsize>(chunk.size()));
          const auto n = ifs.gcount();
          if (n > 0) {
            hasher.update(reinterpret_cast<const uint8_t *>(chunk.data()), static_cast<std::size_t>(n));
          }
        }
        out = hasher.finalize();
        return true;
      } catch (...) {
        return false;
      }
    }

    static bool atomic_replace_file(const std::filesystem::path &src, const std::filesystem::path &dst) noexcept {
#ifdef _WIN32
      return MoveFileExW(src.c_str(), dst.c_str(), MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH) != FALSE;
#else
      std::error_code ec;
      std::filesystem::rename(src, dst, ec);
      return !ec;
#endif
    }

    RollbackDecision try_execute_verified_rollback(const std::filesystem::path &target_exe) noexcept {
      if (target_exe.empty()) {
        return RollbackDecision::MissingBackupOrManifest;
      }
      try {
        const std::filesystem::path prev_path(target_exe.native() + std::filesystem::path(".prev").native());
        const std::filesystem::path manifest_path(target_exe.native() + std::filesystem::path(".prev.manifest").native());
        const std::filesystem::path failed_quarantine(target_exe.native() + std::filesystem::path(".failed").native());

        std::error_code ec;
        if (!std::filesystem::is_regular_file(prev_path, ec) || !std::filesystem::is_regular_file(manifest_path, ec)) {
          return RollbackDecision::MissingBackupOrManifest;
        }
        if (!keys_configured_) {
          return RollbackDecision::RejectedInvalidSignatureOrDigest;
        }

        std::string manifest_txt;
        {
          std::ifstream mfs(manifest_path, std::ios::binary);
          if (!mfs) {
            return RollbackDecision::MissingBackupOrManifest;
          }
          manifest_txt.assign(std::istreambuf_iterator<char>(mfs), std::istreambuf_iterator<char>());
        }
        DualSignedRollbackManifest manifest {};
        if (!parse_rollback_manifest_text(manifest_txt, manifest)) {
          return RollbackDecision::RejectedInvalidSignatureOrDigest;
        }

        vibe::crypto::Sha256Digest actual_sha {};
        if (!hash_file_sha256(prev_path, actual_sha) ||
            !verify_dual_ed25519_rollback_manifest(manifest, actual_sha, online_pubkey_, cold_root_pubkey_)) {
          return RollbackDecision::RejectedInvalidSignatureOrDigest;
        }

        if (std::filesystem::exists(target_exe, ec) && !atomic_replace_file(target_exe, failed_quarantine)) {
          return RollbackDecision::SwapIoFailed;
        }
        if (!atomic_replace_file(prev_path, target_exe)) {
          if (std::filesystem::exists(failed_quarantine, ec)) {
            (void) atomic_replace_file(failed_quarantine, target_exe);
          }
          return RollbackDecision::SwapIoFailed;
        }
        (void) std::filesystem::remove(manifest_path, ec);

        consecutive_failed_starts_ = 0U;
        ++completed_rollbacks_;
        return RollbackDecision::RolledBackToVerifiedPrev;
      } catch (...) {
        return RollbackDecision::SwapIoFailed;
      }
    }

    std::array<uint8_t, 32> online_pubkey_ {};
    std::array<uint8_t, 32> cold_root_pubkey_ {};
    bool keys_configured_ = false;
    uint64_t last_start_tick_ms_ = 0ULL;
    bool current_run_healthy_ = false;
    uint32_t consecutive_failed_starts_ = 0U;
    uint32_t completed_rollbacks_ = 0U;
  };

}  // namespace platf::startup_watchdog
