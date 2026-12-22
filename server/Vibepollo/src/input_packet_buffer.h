/**
 * @file src/input_packet_buffer.h
 * @brief 96-byte stack-inlined queued packet buffer (`inline_packet_bytes_t`, zero heap allocation on
 *        1000Hz mouse/keyboard packets) and NUL-safe 3-byte cross-packet UTF-8 carry state machine
 *        (`utf8_carry_decoder_t`, invalidating partial prefixes on `\0` before discarding `\0`) (< 235 lines).
 */
#pragma once

#include <algorithm>
#include <array>
#include <cstddef>
#include <cstdint>
#include <initializer_list>
#include <string>
#include <utility>
#include <vector>

namespace input {

  class inline_packet_bytes_t {
  public:
    static constexpr std::size_t kInlineCap = 96;

    inline_packet_bytes_t() noexcept = default;

    inline_packet_bytes_t(std::initializer_list<uint8_t> init) {
      assign_range(init.begin(), init.size());
    }

    inline_packet_bytes_t(const std::vector<uint8_t> &vec) {
      assign_range(vec.data(), vec.size());
    }

    inline_packet_bytes_t(std::vector<uint8_t> &&vec) noexcept {
      if (vec.size() <= kInlineCap) {
        size_ = vec.size();
        if (size_ > 0) {
          std::copy_n(vec.data(), size_, inline_buf_.data());
        }
      } else {
        size_ = vec.size();
        heap_buf_ = std::move(vec);
      }
    }

    inline_packet_bytes_t(const inline_packet_bytes_t &o) {
      if (o.size_ <= kInlineCap) {
        size_ = o.size_;
        if (size_ > 0) {
          std::copy_n(o.inline_buf_.data(), size_, inline_buf_.data());
        }
      } else {
        size_ = o.size_;
        heap_buf_ = o.heap_buf_;
      }
    }

    inline_packet_bytes_t(inline_packet_bytes_t &&o) noexcept :
        size_(o.size_),
        inline_buf_(o.inline_buf_),
        heap_buf_(std::move(o.heap_buf_)) {
      o.size_ = 0;
    }

    inline_packet_bytes_t &operator=(const inline_packet_bytes_t &o) {
      if (this != &o) {
        heap_buf_.clear();
        if (o.size_ <= kInlineCap) {
          size_ = o.size_;
          if (size_ > 0) {
            std::copy_n(o.inline_buf_.data(), size_, inline_buf_.data());
          }
        } else {
          size_ = o.size_;
          heap_buf_ = o.heap_buf_;
        }
      }
      return *this;
    }

    inline_packet_bytes_t &operator=(inline_packet_bytes_t &&o) noexcept {
      if (this != &o) {
        size_ = o.size_;
        inline_buf_ = o.inline_buf_;
        heap_buf_ = std::move(o.heap_buf_);
        o.size_ = 0;
      }
      return *this;
    }

    [[nodiscard]] bool empty() const noexcept { return size_ == 0; }
    [[nodiscard]] std::size_t size() const noexcept { return size_; }
    [[nodiscard]] uint8_t *data() noexcept { return size_ <= kInlineCap ? inline_buf_.data() : heap_buf_.data(); }
    [[nodiscard]] const uint8_t *data() const noexcept { return size_ <= kInlineCap ? inline_buf_.data() : heap_buf_.data(); }
    [[nodiscard]] const uint8_t *begin() const noexcept { return data(); }
    [[nodiscard]] const uint8_t *end() const noexcept { return data() + size_; }

  private:
    void assign_range(const uint8_t *ptr, std::size_t n) {
      size_ = n;
      if (n <= kInlineCap) {
        if (n > 0) std::copy_n(ptr, n, inline_buf_.data());
      } else {
        heap_buf_.assign(ptr, ptr + n);
      }
    }

    std::size_t size_ = 0;
    std::array<uint8_t, kInlineCap> inline_buf_ {};
    std::vector<uint8_t> heap_buf_;
  };

  /**
   * @brief Per-client RFC 3629 UTF-8 stream assembler:
   *        - Encountering `\0` (`0x00`) FIRST invalidates any incomplete multi-byte `carry_` prefix and then
   *          drops `\0`, preventing truncated bytes before a NUL terminator from gluing onto the next packet!
   *        - Buffers 1..3 trailing incomplete UTF-8 prefix bytes across genuine MTU/packet splits.
   */
  class utf8_carry_decoder_t {
  public:
    void reset() noexcept {
      carry_len_ = 0;
      carry_need_ = 0;
    }

    [[nodiscard]] uint8_t pending_carry_bytes() const noexcept {
      return carry_len_;
    }

    template<typename EmitFn>
    void consume(const char *raw_bytes, int raw_len, EmitFn &&emit_valid_utf8) {
      if (!raw_bytes || raw_len <= 0) {
        return;
      }
      const std::size_t max_out = 3U + static_cast<std::size_t>(raw_len);
      std::array<char, 256> stack_clean {};
      std::string heap_clean;
      const bool use_heap = max_out > stack_clean.size();
      if (use_heap) {
        heap_clean.resize(max_out);
      }
      char *clean = use_heap ? heap_clean.data() : stack_clean.data();
      std::size_t clean_len = 0;

      for (int idx = 0; idx < raw_len; ++idx) {
        const uint8_t b = static_cast<uint8_t>(raw_bytes[idx]);
        if (b == 0x00U) {
          // NUL terminator acts as a hard string boundary: invalidate partial prefix first, then drop NUL!
          carry_len_ = 0;
          carry_need_ = 0;
          continue;
        }

        if (carry_len_ > 0) {
          const uint8_t b0 = carry_[0];
          const bool valid_cont =
            ((b & 0xC0U) == 0x80U) &&
            !(carry_len_ == 1 && ((b0 == 0xE0U && b < 0xA0U) || (b0 == 0xEDU && b >= 0xA0U) ||
                                  (b0 == 0xF0U && b < 0x90U) || (b0 == 0xF4U && b >= 0x90U)));
          if (valid_cont) {
            if (static_cast<uint8_t>(carry_len_ + 1U) == carry_need_) {
              for (uint8_t k = 0; k < carry_len_; ++k) {
                clean[clean_len++] = static_cast<char>(carry_[k]);
              }
              clean[clean_len++] = static_cast<char>(b);
              carry_len_ = 0;
              carry_need_ = 0;
            } else {
              carry_[carry_len_++] = b;
            }
            continue;
          }
          // Malformed continuation: drop broken prefix and re-evaluate `b` as a fresh lead/ASCII byte!
          carry_len_ = 0;
          carry_need_ = 0;
        }

        if (b < 0x80U) {
          clean[clean_len++] = static_cast<char>(b);
        } else if (b >= 0xC2U && b <= 0xDFU) {
          carry_[0] = b; carry_len_ = 1; carry_need_ = 2;
        } else if (b >= 0xE0U && b <= 0xEFU) {
          carry_[0] = b; carry_len_ = 1; carry_need_ = 3;
        } else if (b >= 0xF0U && b <= 0xF4U) {
          carry_[0] = b; carry_len_ = 1; carry_need_ = 4;
        }
      }

      if (clean_len > 0) {
        emit_valid_utf8(static_cast<const char *>(clean), static_cast<int>(clean_len));
      }
    }

  private:
    std::array<uint8_t, 3> carry_ {};
    uint8_t carry_len_ = 0;
    uint8_t carry_need_ = 0;
  };

}  // namespace input
