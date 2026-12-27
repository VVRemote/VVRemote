/**
 * @file src/vsp_crypto_ed25519.h
 * @brief Clean-room zero-dependency C++23 FIPS 180-4 SHA-512 and RFC 8032 §5.1.7 Ed25519
 *        signature verifier (< 385 lines).
 *
 * Architectural & Security Invariants:
 *  - **Zero External Crypto DLL Dependency**: Designed so `sunshinesvc.exe` (running as `SYSTEM` in
 *    Session 0 without linking OpenSSL or loading third-party DLLs) can verify dual-signed rollback
 *    manifests directly in-process.
 *  - **Strict RFC 8032 §5.1.7 Canonical Verification**:
 *      1. Portable 16-limb (`int64_t`, 16 bits/limb) field arithmetic over `GF(2^255 - 19)` (compiles
 *         identically across MSVC, MinGW-w64, Clang, and GCC without `__int128` dependence).
 *      2. Twisted Edwards extended homogeneous coordinates `(X : Y : Z : T)` with `X * Y = Z * T`.
 *      3. Rejects non-canonical `S >= L` (`L = 2^252 + 27742317777372353535851937790883648493`),
 *         non-canonical field encodings `y >= 2^255 - 19`, and invalid `-0` x-sign encodings.
 */
#pragma once

#include <algorithm>
#include <array>
#include <cstddef>
#include <cstdint>
#include <span>

namespace vibe::crypto::ed25519 {

  inline constexpr std::array<uint64_t, 80> kSha512K = {
    0x428a2f98d728ae22ULL,
    0x7137449123ef65cdULL,
    0xb5c0fbcfec4d3b2fULL,
    0xe9b5dba58189dbbcULL,
    0x3956c25bf348b538ULL,
    0x59f111f1b605d019ULL,
    0x923f82a4af194f9bULL,
    0xab1c5ed5da6d8118ULL,
    0xd807aa98a3030242ULL,
    0x12835b0145706fbeULL,
    0x243185be4ee4b28cULL,
    0x550c7dc3d5ffb4e2ULL,
    0x72be5d74f27b896fULL,
    0x80deb1fe3b1696b1ULL,
    0x9bdc06a725c71235ULL,
    0xc19bf174cf692694ULL,
    0xe49b69c19ef14ad2ULL,
    0xefbe4786384f25e3ULL,
    0x0fc19dc68b8cd5b5ULL,
    0x240ca1cc77ac9c65ULL,
    0x2de92c6f592b0275ULL,
    0x4a7484aa6ea6e483ULL,
    0x5cb0a9dcbd41fbd4ULL,
    0x76f988da831153b5ULL,
    0x983e5152ee66dfabULL,
    0xa831c66d2db43210ULL,
    0xb00327c898fb213fULL,
    0xbf597fc7beef0ee4ULL,
    0xc6e00bf33da88fc2ULL,
    0xd5a79147930aa725ULL,
    0x06ca6351e003826fULL,
    0x142929670a0e6e70ULL,
    0x27b70a8546d22ffcULL,
    0x2e1b21385c26c926ULL,
    0x4d2c6dfc5ac42aedULL,
    0x53380d139d95b3dfULL,
    0x650a73548baf63deULL,
    0x766a0abb3c77b2a8ULL,
    0x81c2c92e47edaee6ULL,
    0x92722c851482353bULL,
    0xa2bfe8a14cf10364ULL,
    0xa81a664bbc423001ULL,
    0xc24b8b70d0f89791ULL,
    0xc76c51a30654be30ULL,
    0xd192e819d6ef5218ULL,
    0xd69906245565a910ULL,
    0xf40e35855771202aULL,
    0x106aa07032bbd1b8ULL,
    0x19a4c116b8d2d0c8ULL,
    0x1e376c085141ab53ULL,
    0x2748774cdf8eeb99ULL,
    0x34b0bcb5e19b48a8ULL,
    0x391c0cb3c5c95a63ULL,
    0x4ed8aa4ae3418acbULL,
    0x5b9cca4f7763e373ULL,
    0x682e6ff3d6b2b8a3ULL,
    0x748f82ee5defb2fcULL,
    0x78a5636f43172f60ULL,
    0x84c87814a1f0ab72ULL,
    0x8cc702081a6439ecULL,
    0x90befffa23631e28ULL,
    0xa4506cebde82bde9ULL,
    0xbef9a3f7b2c67915ULL,
    0xc67178f2e372532bULL,
    0xca273eceea26619cULL,
    0xd186b8c721c0c207ULL,
    0xeada7dd6cde0eb1eULL,
    0xf57d4f7fee6ed178ULL,
    0x06f067aa72176fbaULL,
    0x0a637dc5a2c898a6ULL,
    0x113f9804bef90daeULL,
    0x1b710b35131c471bULL,
    0x28db77f523047d84ULL,
    0x32caab7b40c72493ULL,
    0x3c9ebe0a15c9bebcULL,
    0x431d67c49c100d4cULL,
    0x4cc5d4becb3e42b6ULL,
    0x597f299cfc657e2aULL,
    0x5fcb6fab3ad6faecULL,
    0x6c44198c4a475817ULL,
  };

  [[nodiscard]] constexpr uint64_t rotr64(uint64_t x, unsigned int n) noexcept {
    return (x >> n) | (x << (64U - n));
  }

  class Sha512Hasher {
  public:
    void update(const uint8_t *data, std::size_t len) noexcept {
      for (std::size_t i = 0; i < len; ++i) {
        buf_[buf_len_++] = data[i];
        total_bytes_ += 1ULL;
        if (buf_len_ == 128U) {
          compress(buf_);
          buf_len_ = 0U;
        }
      }
    }

    std::array<uint8_t, 64> finalize() noexcept {
      const uint64_t bit_lo = total_bytes_ << 3U;
      const uint64_t bit_hi = total_bytes_ >> 61U;
      buf_[buf_len_++] = 0x80U;
      if (buf_len_ > 112U) {
        while (buf_len_ < 128U) {
          buf_[buf_len_++] = 0U;
        }
        compress(buf_);
        buf_len_ = 0U;
      }
      while (buf_len_ < 112U) {
        buf_[buf_len_++] = 0U;
      }
      for (int i = 7; i >= 0; --i) {
        buf_[buf_len_++] = static_cast<uint8_t>((bit_hi >> (i * 8)) & 0xFFU);
      }
      for (int i = 7; i >= 0; --i) {
        buf_[buf_len_++] = static_cast<uint8_t>((bit_lo >> (i * 8)) & 0xFFU);
      }
      compress(buf_);

      std::array<uint8_t, 64> out {};
      for (std::size_t i = 0; i < 8U; ++i) {
        for (int b = 7; b >= 0; --b) {
          out[i * 8U + static_cast<std::size_t>(7 - b)] =
            static_cast<uint8_t>((h_[i] >> (static_cast<unsigned>(b) * 8U)) & 0xFFU);
        }
      }
      return out;
    }

  private:
    void compress(const std::array<uint8_t, 128> &blk) noexcept {
      std::array<uint64_t, 80> w {};
      for (std::size_t i = 0; i < 16U; ++i) {
        uint64_t v = 0;
        for (std::size_t b = 0; b < 8U; ++b) {
          v = (v << 8U) | blk[i * 8U + b];
        }
        w[i] = v;
      }
      for (std::size_t i = 16U; i < 80U; ++i) {
        const uint64_t s0 = rotr64(w[i - 15U], 1U) ^ rotr64(w[i - 15U], 8U) ^ (w[i - 15U] >> 7U);
        const uint64_t s1 = rotr64(w[i - 2U], 19U) ^ rotr64(w[i - 2U], 61U) ^ (w[i - 2U] >> 6U);
        w[i] = w[i - 16U] + s0 + w[i - 7U] + s1;
      }
      uint64_t a = h_[0], b = h_[1], c = h_[2], d = h_[3];
      uint64_t e = h_[4], f = h_[5], g = h_[6], hh = h_[7];
      for (std::size_t i = 0; i < 80U; ++i) {
        const uint64_t S1 = rotr64(e, 14U) ^ rotr64(e, 18U) ^ rotr64(e, 41U);
        const uint64_t ch = (e & f) ^ ((~e) & g);
        const uint64_t t1 = hh + S1 + ch + kSha512K[i] + w[i];
        const uint64_t S0 = rotr64(a, 28U) ^ rotr64(a, 34U) ^ rotr64(a, 39U);
        const uint64_t maj = (a & b) ^ (a & c) ^ (b & c);
        const uint64_t t2 = S0 + maj;
        hh = g;
        g = f;
        f = e;
        e = d + t1;
        d = c;
        c = b;
        b = a;
        a = t1 + t2;
      }
      h_[0] += a;
      h_[1] += b;
      h_[2] += c;
      h_[3] += d;
      h_[4] += e;
      h_[5] += f;
      h_[6] += g;
      h_[7] += hh;
    }

    std::array<uint64_t, 8> h_ {
      0x6a09e667f3bcc908ULL,
      0xbb67ae8584caa73bULL,
      0x3c6ef372fe94f82bULL,
      0xa54ff53a5f1d36f1ULL,
      0x510e527fade682d1ULL,
      0x9b05688c2b3e6c1fULL,
      0x1f83d9abfb41bd6bULL,
      0x5be0cd19137e2179ULL,
    };
    std::array<uint8_t, 128> buf_ {};
    std::size_t buf_len_ = 0U;
    uint64_t total_bytes_ = 0ULL;
  };

  using Fe = std::array<int64_t, 16>;

  inline constexpr Fe kFeD = {
    0x78a3,
    0x1359,
    0x4dca,
    0x75eb,
    0xd8ab,
    0x4141,
    0x0a4d,
    0x0070,
    0xe898,
    0x7779,
    0x4079,
    0x8cc7,
    0xfe73,
    0x2b6f,
    0x6cee,
    0x5203
  };
  inline constexpr Fe kFeSqrtM1 = {
    0xa0b0,
    0x4a0e,
    0x1b27,
    0xc4ee,
    0xe478,
    0xad2f,
    0x1806,
    0x2f43,
    0xd7a7,
    0x3dfb,
    0x0099,
    0x2b4d,
    0xdf0b,
    0x4fc1,
    0x2480,
    0x2b83
  };
  inline constexpr Fe kFeBx = {
    0xd51a,
    0x8f25,
    0x2d60,
    0xc956,
    0xa7b2,
    0x9525,
    0xc760,
    0x692c,
    0xdc5c,
    0xfdd6,
    0xe231,
    0xc0a4,
    0x53fe,
    0xcd6e,
    0x36d3,
    0x2169
  };
  inline constexpr Fe kFeBy = {
    0x6658,
    0x6666,
    0x6666,
    0x6666,
    0x6666,
    0x6666,
    0x6666,
    0x6666,
    0x6666,
    0x6666,
    0x6666,
    0x6666,
    0x6666,
    0x6666,
    0x6666,
    0x6666
  };

  inline void fe_carry(Fe &o) noexcept {
    for (int pass = 0; pass < 2; ++pass) {
      for (std::size_t i = 0; i < 16U; ++i) {
        if (i < 15U) {
          const int64_t c = o[i] >> 16;
          o[i + 1U] += c;
          o[i] -= c << 16;
        } else {
          const int64_t c = o[15] >> 15;
          o[0] += 19 * c;
          o[15] -= c << 15;
        }
      }
    }
  }

  [[nodiscard]] inline Fe fe_add(const Fe &a, const Fe &b) noexcept {
    Fe o {};
    for (std::size_t i = 0; i < 16U; ++i) {
      o[i] = a[i] + b[i];
    }
    return o;
  }

  [[nodiscard]] inline Fe fe_sub(const Fe &a, const Fe &b) noexcept {
    Fe o {};
    for (std::size_t i = 0; i < 16U; ++i) {
      o[i] = a[i] - b[i];
    }
    return o;
  }

  [[nodiscard]] inline Fe fe_mul(const Fe &a, const Fe &b) noexcept {
    std::array<int64_t, 31> t {};
    for (std::size_t i = 0; i < 16U; ++i) {
      for (std::size_t j = 0; j < 16U; ++j) {
        t[i + j] += a[i] * b[j];
      }
    }
    for (std::size_t i = 0; i < 15U; ++i) {
      t[i] += 38 * t[i + 16U];
    }
    Fe o {};
    for (std::size_t i = 0; i < 16U; ++i) {
      o[i] = t[i];
    }
    fe_carry(o);
    return o;
  }

  [[nodiscard]] inline Fe fe_sq(const Fe &a) noexcept {
    return fe_mul(a, a);
  }

  [[nodiscard]] inline Fe fe_pow2523(const Fe &z) noexcept {
    Fe out = z;
    for (int i = 250; i >= 0; --i) {
      out = fe_sq(out);
      if (i != 1) {
        out = fe_mul(out, z);
      }
    }
    return out;
  }

  [[nodiscard]] inline Fe fe_inv(const Fe &z) noexcept {
    Fe out = z;
    for (int i = 253; i >= 0; --i) {
      out = fe_sq(out);
      if (i != 2 && i != 4) {
        out = fe_mul(out, z);
      }
    }
    return out;
  }

  [[nodiscard]] inline std::array<uint8_t, 32> fe_to_bytes(Fe t) noexcept {
    fe_carry(t);
    Fe m {};
    int64_t carry = (t[0] + 19) >> 16;
    m[0] = (t[0] + 19) - (carry << 16);
    for (std::size_t i = 1; i < 15U; ++i) {
      const int64_t v = t[i] + carry;
      carry = v >> 16;
      m[i] = v - (carry << 16);
    }
    m[15] = t[15] + carry - 0x8000;
    const int64_t mask = -((m[15] >> 15) & 1);
    for (std::size_t i = 0; i < 16U; ++i) {
      t[i] = (t[i] & mask) | (m[i] & (~mask));
    }
    std::array<uint8_t, 32> out {};
    for (std::size_t i = 0; i < 16U; ++i) {
      out[2U * i] = static_cast<uint8_t>(t[i] & 0xFF);
      out[2U * i + 1U] = static_cast<uint8_t>((t[i] >> 8) & 0xFF);
    }
    return out;
  }

  [[nodiscard]] inline bool unpack_canonical_y(const std::array<uint8_t, 32> &s, Fe &out_y) noexcept {
    std::array<uint8_t, 32> clean = s;
    clean[31] &= 0x7FU;
    for (std::size_t i = 0; i < 16U; ++i) {
      out_y[i] = static_cast<int64_t>(clean[2U * i]) | (static_cast<int64_t>(clean[2U * i + 1U]) << 8);
    }
    return fe_to_bytes(out_y) == clean;
  }

  struct ExtPoint {
    Fe X {}, Y {}, Z {}, T {};
  };

  [[nodiscard]] inline ExtPoint point_neutral() noexcept {
    ExtPoint p {};
    p.Y[0] = 1;
    p.Z[0] = 1;
    return p;
  }

  [[nodiscard]] inline ExtPoint point_add(const ExtPoint &p, const ExtPoint &q) noexcept {
    const Fe a = fe_mul(fe_sub(p.Y, p.X), fe_sub(q.Y, q.X));
    const Fe b = fe_mul(fe_add(p.Y, p.X), fe_add(q.Y, q.X));
    const Fe d2 = fe_add(kFeD, kFeD);
    const Fe c = fe_mul(fe_mul(p.T, q.T), d2);
    const Fe dd = fe_mul(fe_add(p.Z, p.Z), q.Z);
    const Fe e = fe_sub(b, a);
    const Fe f = fe_sub(dd, c);
    const Fe g = fe_add(dd, c);
    const Fe h = fe_add(b, a);
    return ExtPoint {fe_mul(e, f), fe_mul(g, h), fe_mul(f, g), fe_mul(e, h)};
  }

  [[nodiscard]] inline std::array<uint8_t, 32> point_encode(const ExtPoint &p) noexcept {
    const Fe zi = fe_inv(p.Z);
    const auto x_bytes = fe_to_bytes(fe_mul(p.X, zi));
    auto y_bytes = fe_to_bytes(fe_mul(p.Y, zi));
    y_bytes[31] ^= static_cast<uint8_t>((x_bytes[0] & 1U) << 7U);
    return y_bytes;
  }

  [[nodiscard]] inline bool point_decompress(const std::array<uint8_t, 32> &enc, ExtPoint &out_p) noexcept {
    Fe y {};
    if (!unpack_canonical_y(enc, y)) {
      return false;
    }
    const uint8_t x_sign = (enc[31] >> 7U) & 1U;
    Fe one {};
    one[0] = 1;
    const Fe y2 = fe_sq(y);
    const Fe u = fe_sub(y2, one);
    const Fe v = fe_add(fe_mul(y2, kFeD), one);
    const Fe v3 = fe_mul(v, fe_sq(v));
    const Fe uv7 = fe_mul(fe_mul(u, v3), fe_sq(fe_sq(v)));
    Fe x = fe_mul(fe_mul(u, v3), fe_pow2523(uv7));

    const auto vx2 = fe_to_bytes(fe_mul(v, fe_sq(x)));
    if (vx2 != fe_to_bytes(u)) {
      if (vx2 != fe_to_bytes(fe_sub(Fe {}, u))) {
        return false;
      }
      x = fe_mul(x, kFeSqrtM1);
    }
    const auto xb = fe_to_bytes(x);
    bool x_is_zero = true;
    for (uint8_t b : xb) {
      x_is_zero = x_is_zero && (b == 0U);
    }
    if (x_is_zero && x_sign == 1U) {
      return false;
    }
    if ((xb[0] & 1U) != x_sign) {
      x = fe_sub(Fe {}, x);
    }

    out_p = ExtPoint {x, y, one, fe_mul(x, y)};
    return true;
  }

  [[nodiscard]] inline ExtPoint scalar_mul(ExtPoint base, const std::array<uint8_t, 32> &scalar_le) noexcept {
    ExtPoint acc = point_neutral();
    for (std::size_t i = 0; i < 256U; ++i) {
      if (((scalar_le[i >> 3U] >> (i & 7U)) & 1U) != 0U) {
        acc = point_add(acc, base);
      }
      base = point_add(base, base);
    }
    return acc;
  }

  inline constexpr std::array<uint8_t, 32> kOrderL = {
    0xed,
    0xd3,
    0xf5,
    0x5c,
    0x1a,
    0x63,
    0x12,
    0x58,
    0xd6,
    0x9c,
    0xf7,
    0xa2,
    0xde,
    0xf9,
    0xde,
    0x14,
    0x00,
    0x00,
    0x00,
    0x00,
    0x00,
    0x00,
    0x00,
    0x00,
    0x00,
    0x00,
    0x00,
    0x00,
    0x00,
    0x00,
    0x00,
    0x10
  };

  [[nodiscard]] constexpr bool is_scalar_canonical_lt_L(const std::array<uint8_t, 32> &s) noexcept {
    for (int i = 31; i >= 0; --i) {
      const auto idx = static_cast<std::size_t>(i);
      if (s[idx] < kOrderL[idx]) {
        return true;
      }
      if (s[idx] > kOrderL[idx]) {
        return false;
      }
    }
    return false;
  }

  [[nodiscard]] inline std::array<uint8_t, 32> reduce_sha512_mod_L(const std::array<uint8_t, 64> &h_le) noexcept {
    std::array<uint8_t, 33> rem {};
    for (int bit = 511; bit >= 0; --bit) {
      uint16_t carry = static_cast<uint16_t>((h_le[static_cast<std::size_t>(bit >> 3)] >> (bit & 7)) & 1U);
      for (std::size_t j = 0; j < 33U; ++j) {
        const uint16_t v = static_cast<uint16_t>((static_cast<uint16_t>(rem[j]) << 1U) | carry);
        rem[j] = static_cast<uint8_t>(v & 0xFFU);
        carry = static_cast<uint16_t>(v >> 8U);
      }
      bool ge_L = (rem[32] != 0U);
      if (!ge_L) {
        ge_L = true;
        for (int j = 31; j >= 0; --j) {
          const auto idx = static_cast<std::size_t>(j);
          if (rem[idx] < kOrderL[idx]) {
            ge_L = false;
            break;
          }
          if (rem[idx] > kOrderL[idx]) {
            ge_L = true;
            break;
          }
        }
      }
      if (ge_L) {
        int16_t borrow = 0;
        for (std::size_t j = 0; j < 32U; ++j) {
          const int16_t diff = static_cast<int16_t>(rem[j]) - static_cast<int16_t>(kOrderL[j]) - borrow;
          rem[j] = static_cast<uint8_t>(diff & 0xFF);
          borrow = (diff < 0) ? 1 : 0;
        }
        rem[32] = static_cast<uint8_t>(static_cast<int16_t>(rem[32]) - borrow);
      }
    }
    std::array<uint8_t, 32> out {};
    std::copy_n(rem.begin(), 32U, out.begin());
    return out;
  }

  [[nodiscard]] inline bool verify_ed25519(
    const std::array<uint8_t, 32> &pubkey,
    const std::array<uint8_t, 64> &sig,
    std::span<const uint8_t> msg
  ) noexcept {
    std::array<uint8_t, 32> r_bytes {}, s_bytes {};
    std::copy_n(sig.begin(), 32U, r_bytes.begin());
    std::copy_n(sig.begin() + 32, 32U, s_bytes.begin());
    if (!is_scalar_canonical_lt_L(s_bytes)) {
      return false;
    }

    ExtPoint A {}, R {};
    if (!point_decompress(pubkey, A) || !point_decompress(r_bytes, R)) {
      return false;
    }

    Sha512Hasher h;
    h.update(r_bytes.data(), 32U);
    h.update(pubkey.data(), 32U);
    if (!msg.empty()) {
      h.update(msg.data(), msg.size());
    }
    const auto k_scalar = reduce_sha512_mod_L(h.finalize());

    Fe one {};
    one[0] = 1;
    const ExtPoint B {kFeBx, kFeBy, one, fe_mul(kFeBx, kFeBy)};
    const ExtPoint lhs = scalar_mul(B, s_bytes);
    const ExtPoint rhs = point_add(R, scalar_mul(A, k_scalar));
    return point_encode(lhs) == point_encode(rhs);
  }

}  // namespace vibe::crypto::ed25519
