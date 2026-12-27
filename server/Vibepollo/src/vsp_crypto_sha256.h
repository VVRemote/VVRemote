/**
 * @file src/vsp_crypto_sha256.h
 * @brief Clean-room zero-dependency C++23 FIPS 180-4 SHA-256 & canonical lowercase hex helpers (< 190 lines).
 *
 * Shared Single-Source-of-Truth Crypto Utility:
 *  - Consumed by `src/vsp_virtual_display_lifecycle.h` (`SHA-256("vsp1-sudovda-ed25519-v1:" || pubkey_hex)`)
 *    and `src/platform/windows/service_startup_watchdog.h` (`.prev` binary SHA-256 integrity check),
 *    eliminating duplicate hashing or hex-parsing helpers and keeping `sunshinesvc.exe` free of
 *    external OpenSSL DLL dependencies.
 */
#pragma once

#include <array>
#include <cstddef>
#include <cstdint>
#include <span>
#include <string>
#include <string_view>

namespace vibe::crypto {

  using Sha256Digest = std::array<uint8_t, 32>;

  namespace detail {
    inline constexpr std::array<uint32_t, 64> kSha256K = {
      0x428a2f98U,
      0x71374491U,
      0xb5c0fbcfU,
      0xe9b5dba5U,
      0x3956c25bU,
      0x59f111f1U,
      0x923f82a4U,
      0xab1c5ed5U,
      0xd807aa98U,
      0x12835b01U,
      0x243185beU,
      0x550c7dc3U,
      0x72be5d74U,
      0x80deb1feU,
      0x9bdc06a7U,
      0xc19bf174U,
      0xe49b69c1U,
      0xefbe4786U,
      0x0fc19dc6U,
      0x240ca1ccU,
      0x2de92c6fU,
      0x4a7484aaU,
      0x5cb0a9dcU,
      0x76f988daU,
      0x983e5152U,
      0xa831c66dU,
      0xb00327c8U,
      0xbf597fc7U,
      0xc6e00bf3U,
      0xd5a79147U,
      0x06ca6351U,
      0x14292967U,
      0x27b70a85U,
      0x2e1b2138U,
      0x4d2c6dfcU,
      0x53380d13U,
      0x650a7354U,
      0x766a0abbU,
      0x81c2c92eU,
      0x92722c85U,
      0xa2bfe8a1U,
      0xa81a664bU,
      0xc24b8b70U,
      0xc76c51a3U,
      0xd192e819U,
      0xd6990624U,
      0xf40e3585U,
      0x106aa070U,
      0x19a4c116U,
      0x1e376c08U,
      0x2748774cU,
      0x34b0bcb5U,
      0x391c0cb3U,
      0x4ed8aa4aU,
      0x5b9cca4fU,
      0x682e6ff3U,
      0x748f82eeU,
      0x78a5636fU,
      0x84c87814U,
      0x8cc70208U,
      0x90befffaU,
      0xa4506cebU,
      0xbef9a3f7U,
      0xc67178f2U,
    };

    [[nodiscard]] constexpr uint32_t rotr32(uint32_t x, unsigned int n) noexcept {
      return (x >> n) | (x << (32U - n));
    }
  }  // namespace detail

  /// Streaming FIPS 180-4 SHA-256 context (`constexpr`-capable).
  class Sha256Hasher {
  public:
    constexpr Sha256Hasher() noexcept = default;

    constexpr void update(const uint8_t *data, std::size_t len) noexcept {
      for (std::size_t i = 0; i < len; ++i) {
        block_[block_len_++] = data[i];
        total_bits_ += 8ULL;
        if (block_len_ == 64U) {
          compress_block(block_);
          block_len_ = 0U;
        }
      }
    }

    constexpr void update_sv(std::string_view sv) noexcept {
      for (char c : sv) {
        const uint8_t b = static_cast<uint8_t>(static_cast<unsigned char>(c));
        update(&b, 1U);
      }
    }

    [[nodiscard]] constexpr Sha256Digest finalize() noexcept {
      const uint64_t bit_len = total_bits_;
      block_[block_len_++] = 0x80U;
      if (block_len_ > 56U) {
        while (block_len_ < 64U) {
          block_[block_len_++] = 0U;
        }
        compress_block(block_);
        block_len_ = 0U;
      }
      while (block_len_ < 56U) {
        block_[block_len_++] = 0U;
      }
      for (int i = 7; i >= 0; --i) {
        block_[block_len_++] = static_cast<uint8_t>((bit_len >> (static_cast<unsigned>(i) * 8U)) & 0xFFU);
      }
      compress_block(block_);

      Sha256Digest out {};
      for (std::size_t i = 0; i < 8U; ++i) {
        out[i * 4U + 0U] = static_cast<uint8_t>((state_[i] >> 24U) & 0xFFU);
        out[i * 4U + 1U] = static_cast<uint8_t>((state_[i] >> 16U) & 0xFFU);
        out[i * 4U + 2U] = static_cast<uint8_t>((state_[i] >> 8U) & 0xFFU);
        out[i * 4U + 3U] = static_cast<uint8_t>(state_[i] & 0xFFU);
      }
      return out;
    }

  private:
    constexpr void compress_block(const std::array<uint8_t, 64> &blk) noexcept {
      std::array<uint32_t, 64> w {};
      for (std::size_t i = 0; i < 16U; ++i) {
        w[i] = (static_cast<uint32_t>(blk[i * 4U + 0U]) << 24U) |
               (static_cast<uint32_t>(blk[i * 4U + 1U]) << 16U) |
               (static_cast<uint32_t>(blk[i * 4U + 2U]) << 8U) |
               static_cast<uint32_t>(blk[i * 4U + 3U]);
      }
      for (std::size_t i = 16U; i < 64U; ++i) {
        const uint32_t s0 = detail::rotr32(w[i - 15U], 7U) ^ detail::rotr32(w[i - 15U], 18U) ^ (w[i - 15U] >> 3U);
        const uint32_t s1 = detail::rotr32(w[i - 2U], 17U) ^ detail::rotr32(w[i - 2U], 19U) ^ (w[i - 2U] >> 10U);
        w[i] = w[i - 16U] + s0 + w[i - 7U] + s1;
      }

      uint32_t a = state_[0], b = state_[1], c = state_[2], d = state_[3];
      uint32_t e = state_[4], f = state_[5], g = state_[6], h = state_[7];
      for (std::size_t i = 0; i < 64U; ++i) {
        const uint32_t S1 = detail::rotr32(e, 6U) ^ detail::rotr32(e, 11U) ^ detail::rotr32(e, 25U);
        const uint32_t ch = (e & f) ^ ((~e) & g);
        const uint32_t temp1 = h + S1 + ch + detail::kSha256K[i] + w[i];
        const uint32_t S0 = detail::rotr32(a, 2U) ^ detail::rotr32(a, 13U) ^ detail::rotr32(a, 22U);
        const uint32_t maj = (a & b) ^ (a & c) ^ (b & c);
        const uint32_t temp2 = S0 + maj;
        h = g;
        g = f;
        f = e;
        e = d + temp1;
        d = c;
        c = b;
        b = a;
        a = temp1 + temp2;
      }
      state_[0] += a;
      state_[1] += b;
      state_[2] += c;
      state_[3] += d;
      state_[4] += e;
      state_[5] += f;
      state_[6] += g;
      state_[7] += h;
    }

    std::array<uint32_t, 8> state_ {
      0x6a09e667U,
      0xbb67ae85U,
      0x3c6ef372U,
      0xa54ff53aU,
      0x510e527fU,
      0x9b05688cU,
      0x1f83d9abU,
      0x5be0cd19U,
    };
    std::array<uint8_t, 64> block_ {};
    std::size_t block_len_ = 0U;
    uint64_t total_bits_ = 0ULL;
  };

  [[nodiscard]] constexpr Sha256Digest sha256_sv(std::string_view sv) noexcept {
    Sha256Hasher h;
    h.update_sv(sv);
    return h.finalize();
  }

  [[nodiscard]] inline Sha256Digest sha256_bytes(std::span<const uint8_t> bytes) noexcept {
    Sha256Hasher h;
    if (!bytes.empty()) {
      h.update(bytes.data(), bytes.size());
    }
    return h.finalize();
  }

  [[nodiscard]] constexpr int hex_nibble(char ch) noexcept {
    if (ch >= '0' && ch <= '9') {
      return ch - '0';
    }
    if (ch >= 'a' && ch <= 'f') {
      return ch - 'a' + 10;
    }
    if (ch >= 'A' && ch <= 'F') {
      return ch - 'A' + 10;
    }
    return -1;
  }

  template<std::size_t N>
  [[nodiscard]] constexpr bool decode_fixed_hex(std::string_view hex, std::array<uint8_t, N> &out) noexcept {
    if (hex.size() != N * 2U) {
      return false;
    }
    for (std::size_t i = 0; i < N; ++i) {
      const int hi = hex_nibble(hex[i * 2U]);
      const int lo = hex_nibble(hex[i * 2U + 1U]);
      if (hi < 0 || lo < 0) {
        return false;
      }
      out[i] = static_cast<uint8_t>((hi << 4) | lo);
    }
    return true;
  }

  [[nodiscard]] inline std::string encode_hex_lower(std::span<const uint8_t> bytes) {
    static constexpr char kHex[] = "0123456789abcdef";
    std::string out;
    out.resize(bytes.size() * 2U);
    for (std::size_t i = 0; i < bytes.size(); ++i) {
      out[i * 2U] = kHex[(bytes[i] >> 4U) & 0x0FU];
      out[i * 2U + 1U] = kHex[bytes[i] & 0x0FU];
    }
    return out;
  }

  [[nodiscard]] inline bool normalize_ed25519_hex64_lower(std::string_view raw, std::string &out_lower) {
    std::array<uint8_t, 32> decoded {};
    if (!decode_fixed_hex(raw, decoded)) {
      return false;
    }
    out_lower = encode_hex_lower(decoded);
    return true;
  }

  // NIST FIPS 180-4 compile-time self-check: SHA-256("abc") == ba7816bf...f20015ad
  static_assert(sha256_sv("abc")[0] == 0xbaU && sha256_sv("abc")[1] == 0x78U && sha256_sv("abc")[31] == 0xadU);

}  // namespace vibe::crypto
