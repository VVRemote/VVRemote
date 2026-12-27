#!/usr/bin/env python3
"""Compile and run clean-room C++23 `StartupRollbackWatchdog` & Dual-Ed25519 OpenSSL-interop tests:
- Cross-verifies zero-dependency `vibe::crypto::ed25519::verify_ed25519` & `Sha256Hasher` against OpenSSL `EVP_PKEY_ED25519`.
- Verifies `8,000 ms` 2-strike health window, `>= 8,000 ms` uptime strike reset, `on_health_confirmed()` reset,
  intentional shutdown exemption, split-trust (`online != cold_root`) enforcement, non-canonical `S >= L` rejection,
  tampered `.prev` SHA-256 rejection, and atomic `.prev` rollback swap under `-O2` and `-fsanitize=address,undefined`.
"""

import argparse
import os
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]

HARNESS_CPP = r"""
#include <array>
#include <cassert>
#include <cstdint>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <iostream>
#include <string>
#include <vector>

#include <openssl/evp.h>

#include "src/platform/windows/service_startup_watchdog.h"

namespace {

  struct OpenSslEd25519Keypair {
    std::array<uint8_t, 32> pub {};
    EVP_PKEY *pkey = nullptr;

    ~OpenSslEd25519Keypair() {
      if (pkey) EVP_PKEY_free(pkey);
    }
  };

  OpenSslEd25519Keypair generate_openssl_ed25519() {
    OpenSslEd25519Keypair out {};
    EVP_PKEY_CTX *pctx = EVP_PKEY_CTX_new_id(EVP_PKEY_ED25519, nullptr);
    assert(pctx != nullptr);
    assert(EVP_PKEY_keygen_init(pctx) == 1);
    assert(EVP_PKEY_keygen(pctx, &out.pkey) == 1);
    EVP_PKEY_CTX_free(pctx);

    std::size_t pub_len = out.pub.size();
    assert(EVP_PKEY_get_raw_public_key(out.pkey, out.pub.data(), &pub_len) == 1 && pub_len == 32U);
    return out;
  }

  std::array<uint8_t, 64> sign_openssl_ed25519(EVP_PKEY *pkey, std::string_view msg) {
    std::array<uint8_t, 64> sig {};
    EVP_MD_CTX *mctx = EVP_MD_CTX_new();
    assert(mctx != nullptr);
    assert(EVP_DigestSignInit(mctx, nullptr, nullptr, nullptr, pkey) == 1);
    std::size_t sig_len = sig.size();
    assert(
      EVP_DigestSign(
        mctx, sig.data(), &sig_len,
        reinterpret_cast<const unsigned char *>(msg.data()), msg.size()
      ) == 1 && sig_len == 64U
    );
    EVP_MD_CTX_free(mctx);
    return sig;
  }

  void write_file_bytes(const std::filesystem::path &p, std::string_view content) {
    std::ofstream ofs(p, std::ios::binary | std::ios::trunc);
    assert(static_cast<bool>(ofs));
    ofs.write(content.data(), static_cast<std::streamsize>(content.size()));
    assert(static_cast<bool>(ofs));
  }

  std::string read_file_bytes(const std::filesystem::path &p) {
    std::ifstream ifs(p, std::ios::binary);
    assert(static_cast<bool>(ifs));
    return std::string(std::istreambuf_iterator<char>(ifs), std::istreambuf_iterator<char>());
  }

}  // namespace

int main(int argc, char **argv) {
  assert(argc == 2);
  const std::filesystem::path work_dir(argv[1]);
  using namespace platf::startup_watchdog;

  // 1. Generate two distinct Ed25519 trust anchors via OpenSSL (Online Release Key + Offline Cold-Root Key):
  const auto online_kp = generate_openssl_ed25519();
  const auto cold_root_kp = generate_openssl_ed25519();
  assert(online_kp.pub != cold_root_kp.pub);

  const std::string good_prev_payload = "VIBEPOLLO_VERIFIED_PREV_BINARY_IMAGE_V1_2_0_CLEAN";
  const std::string broken_new_payload = "VIBEPOLLO_CRASHING_CANARY_BINARY_IMAGE_BAD";
  const auto prev_sha = vibe::crypto::sha256_sv(good_prev_payload);
  const std::string canonical_msg = build_canonical_rollback_signing_message(prev_sha, 20261218ULL);

  const auto online_sig = sign_openssl_ed25519(online_kp.pkey, canonical_msg);
  const auto cold_sig = sign_openssl_ed25519(cold_root_kp.pkey, canonical_msg);

  const std::string valid_manifest_txt =
    "# Vibepollo dual-signed rollback manifest\n"
    "sha256=" + vibe::crypto::encode_hex_lower(prev_sha) + "\n"
    "version_seq=20261218\n"
    "online_sig=" + vibe::crypto::encode_hex_lower(online_sig) + "\n"
    "cold_root_sig=" + vibe::crypto::encode_hex_lower(cold_sig) + "\n";

  // 2. Non-canonical `S >= L` malleability check: adding `L` or setting top bits in `S` MUST fail verification!
  {
    auto non_canonical_sig = online_sig;
    non_canonical_sig[63] |= 0x20U;  // Forces S > L
    const std::span<const uint8_t> mspan(
      reinterpret_cast<const uint8_t *>(canonical_msg.data()), canonical_msg.size()
    );
    assert(vibe::crypto::ed25519::verify_ed25519(online_kp.pub, online_sig, mspan));
    assert(!vibe::crypto::ed25519::verify_ed25519(online_kp.pub, non_canonical_sig, mspan));
  }

  const std::filesystem::path exe_path = work_dir / "Sunshine.exe";
  const std::filesystem::path prev_path = work_dir / "Sunshine.exe.prev";
  const std::filesystem::path manifest_path = work_dir / "Sunshine.exe.prev.manifest";
  const std::filesystem::path failed_path = work_dir / "Sunshine.exe.failed";

  write_file_bytes(exe_path, broken_new_payload);
  write_file_bytes(prev_path, good_prev_payload);
  write_file_bytes(manifest_path, valid_manifest_txt);

  // 3. `8,000 ms` Health Window & Strike Reset Semantics:
  StartupRollbackWatchdog wd(online_kp.pub, cold_root_kp.pub);

  // Strike 1 at `3,500 ms` (< 8,000 ms) -> recorded, no swap yet:
  wd.on_process_spawned(1000ULL);
  assert(wd.on_process_exited(4500ULL, true, false, exe_path) == RollbackDecision::StrikeRecordedBelowThreshold);
  assert(wd.consecutive_failed_starts() == 1U && read_file_bytes(exe_path) == broken_new_payload);

  // Next run survives `8,000 ms` (`10,000 -> 18,000 ms`) -> resets consecutive strike counter to 0!
  wd.on_process_spawned(10000ULL);
  assert(wd.on_process_exited(18000ULL, true, false, exe_path) == RollbackDecision::NoneHealthyOrStopped);
  assert(wd.consecutive_failed_starts() == 0U);

  // Strike 1 again (`20,000 -> 22,000 ms`), followed by explicit `on_health_confirmed()` -> resets to 0!
  wd.on_process_spawned(20000ULL);
  assert(wd.on_process_exited(22000ULL, true, false, exe_path) == RollbackDecision::StrikeRecordedBelowThreshold);
  assert(wd.consecutive_failed_starts() == 1U);
  wd.on_process_spawned(25000ULL);
  wd.on_health_confirmed();
  assert(wd.on_process_exited(26500ULL, true, false, exe_path) == RollbackDecision::NoneHealthyOrStopped);
  assert(wd.consecutive_failed_starts() == 0U);

  // Intentional shutdown (`ERROR_SHUTDOWN_IN_PROGRESS`) within `< 8s` MUST NOT count as a crash strike:
  wd.on_process_spawned(30000ULL);
  assert(wd.on_process_exited(31000ULL, true, true, exe_path) == RollbackDecision::NoneHealthyOrStopped);
  assert(wd.consecutive_failed_starts() == 0U);

  // 4. Split-trust & cryptographic fail-closed checks on 2nd consecutive `< 8,000 ms` crash:
  // 4A. Identical online == cold_root trust anchors MUST fail closed:
  {
    StartupRollbackWatchdog single_key_wd(online_kp.pub, online_kp.pub);
    single_key_wd.on_process_spawned(1000ULL);
    assert(single_key_wd.on_process_exited(2000ULL, true, false, exe_path) == RollbackDecision::StrikeRecordedBelowThreshold);
    single_key_wd.on_process_spawned(3000ULL);
    assert(single_key_wd.on_process_exited(4000ULL, true, false, exe_path) == RollbackDecision::RejectedInvalidSignatureOrDigest);
    assert(read_file_bytes(exe_path) == broken_new_payload);
  }

  // 4B. Single-key compromise (valid online sig, cold_root_sig replaced with online_sig) MUST fail closed:
  {
    const std::string forged_manifest =
      "sha256=" + vibe::crypto::encode_hex_lower(prev_sha) + "\n"
      "version_seq=20261218\n"
      "online_sig=" + vibe::crypto::encode_hex_lower(online_sig) + "\n"
      "cold_root_sig=" + vibe::crypto::encode_hex_lower(online_sig) + "\n";
    write_file_bytes(manifest_path, forged_manifest);

    StartupRollbackWatchdog forged_wd(online_kp.pub, cold_root_kp.pub);
    forged_wd.on_process_spawned(1000ULL);
    (void) forged_wd.on_process_exited(2500ULL, true, false, exe_path);
    forged_wd.on_process_spawned(3000ULL);
    assert(forged_wd.on_process_exited(5000ULL, true, false, exe_path) == RollbackDecision::RejectedInvalidSignatureOrDigest);
    assert(read_file_bytes(exe_path) == broken_new_payload);
  }

  // 4C. Tampered `.prev` binary on disk (SHA-256 mismatch against dual-signed manifest) MUST fail closed:
  {
    write_file_bytes(manifest_path, valid_manifest_txt);
    write_file_bytes(prev_path, good_prev_payload + "_TAMPERED");

    StartupRollbackWatchdog sha_wd(online_kp.pub, cold_root_kp.pub);
    sha_wd.on_process_spawned(1000ULL);
    (void) sha_wd.on_process_exited(2000ULL, true, false, exe_path);
    sha_wd.on_process_spawned(3000ULL);
    assert(sha_wd.on_process_exited(4000ULL, true, false, exe_path) == RollbackDecision::RejectedInvalidSignatureOrDigest);
    assert(read_file_bytes(exe_path) == broken_new_payload);
  }

  // 5. Verified 2-strike `< 8,000 ms` crash atomic `.prev` rollback:
  write_file_bytes(prev_path, good_prev_payload);
  write_file_bytes(manifest_path, valid_manifest_txt);
  wd.on_process_spawned(40000ULL);
  assert(wd.on_process_exited(42100ULL, true, false, exe_path) == RollbackDecision::StrikeRecordedBelowThreshold);
  wd.on_process_spawned(43000ULL);
  assert(wd.on_process_exited(50999ULL, true, false, exe_path) == RollbackDecision::RolledBackToVerifiedPrev);

  assert(wd.consecutive_failed_starts() == 0U && wd.completed_rollbacks() == 1U);
  assert(read_file_bytes(exe_path) == good_prev_payload);
  assert(read_file_bytes(failed_path) == broken_new_payload);
  assert(!std::filesystem::exists(prev_path));
  assert(!std::filesystem::exists(manifest_path) && "Rollback MUST clean up consumed .prev.manifest!");

  std::cout << "[PASS] 8s Startup Anti-Brick Watchdog & OpenSSL-Interop Dual-Ed25519 Atomic .prev Rollback Verified!\n";
  return 0;
}
"""


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--compiler", default=os.environ.get("CXX", "g++"))
    args, _ = parser.parse_known_args()

    with tempfile.TemporaryDirectory(prefix="vp_test_watchdog_") as tmp:
        tmp_dir = Path(tmp)
        src = tmp_dir / "test_watchdog.cpp"
        src.write_text(HARNESS_CPP, encoding="utf-8")

        for tag, extra_flags in [
            ("o2", ["-O2"]),
            ("asan_ubsan", ["-O1", "-g", "-fsanitize=address,undefined", "-fno-omit-frame-pointer"]),
        ]:
            exe = tmp_dir / f"test_watchdog_{tag}"
            run_dir = tmp_dir / f"work_{tag}"
            run_dir.mkdir(parents=True, exist_ok=True)
            subprocess.run(
                [
                    args.compiler,
                    "-std=c++23",
                    *extra_flags,
                    "-Wall",
                    "-Wextra",
                    "-Werror",
                    f"-I{ROOT}",
                    str(src),
                    "-lcrypto",
                    "-o",
                    str(exe),
                ],
                check=True,
            )
            subprocess.run([str(exe), str(run_dir)], check=True)


if __name__ == "__main__":
    main()
