/**
 * @file src/video_fec.h
 * @brief Thread-owned Reed-Solomon codec LRU cache and reusable scratch buffers for video FEC encoding.
 */
#pragma once

#include <algorithm>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <list>
#include <memory>
#include <string_view>
#include <unordered_map>
#include <utility>
#include <vector>

extern "C" {
#include "rswrapper.h"
}

namespace stream::fec {
  struct rs_deleter_t {
    void operator()(reed_solomon *rs) const noexcept {
      reed_solomon_release(rs);
    }
  };

  using rs_t = std::unique_ptr<reed_solomon, rs_deleter_t>;

  struct buffer_descriptor_t {
    const char *buffer {nullptr};
    std::size_t size {0};

    buffer_descriptor_t(const char *buffer, std::size_t size):
        buffer(buffer),
        size(size) {
    }

    buffer_descriptor_t() = default;
  };

  /// Bounded LRU cache of Reed-Solomon codecs keyed by (data_shards, parity_shards).
  /// Intended to be owned on a single sender thread's stack (no mutex required,
  /// and automatic teardown via rs_t deleter before static/global shutdown).
  class rs_cache_t {
  public:
    static constexpr std::size_t default_capacity = 64;

    explicit rs_cache_t(std::size_t capacity = default_capacity):
        max_entries_(std::max<std::size_t>(1, capacity)) {
      index_.reserve(max_entries_);
    }

    rs_cache_t(const rs_cache_t &) = delete;
    rs_cache_t &operator=(const rs_cache_t &) = delete;
    rs_cache_t(rs_cache_t &&) noexcept = default;
    rs_cache_t &operator=(rs_cache_t &&) noexcept = default;
    ~rs_cache_t() = default;

    static constexpr std::uint16_t make_key(std::size_t data_shards, std::size_t parity_shards) noexcept {
      return static_cast<std::uint16_t>((data_shards << 8) | parity_shards);
    }

    reed_solomon *get_or_create(std::size_t data_shards, std::size_t parity_shards) {
      if (data_shards == 0 || parity_shards == 0 ||
          data_shards > DATA_SHARDS_MAX || parity_shards > DATA_SHARDS_MAX ||
          data_shards + parity_shards > DATA_SHARDS_MAX) {
        return nullptr;
      }

      const auto key = make_key(data_shards, parity_shards);
      if (const auto it = index_.find(key); it != index_.end()) {
        if (it->second != lru_.begin()) {
          lru_.splice(lru_.begin(), lru_, it->second);
        }
        return it->second->second.get();
      }

      rs_t rs {reed_solomon_new(static_cast<int>(data_shards), static_cast<int>(parity_shards))};
      if (!rs) {
        return nullptr;
      }

      if (lru_.size() >= max_entries_) {
        index_.erase(lru_.back().first);
        lru_.pop_back();
      }

      auto *raw = rs.get();
      lru_.emplace_front(key, std::move(rs));
      index_.emplace(key, lru_.begin());
      return raw;
    }

    std::size_t size() const noexcept {
      return lru_.size();
    }

    std::size_t capacity() const noexcept {
      return max_entries_;
    }

    void clear() noexcept {
      index_.clear();
      lru_.clear();
    }

  private:
    using list_t = std::list<std::pair<std::uint16_t, rs_t>>;

    std::size_t max_entries_;
    // Declared before index_ so index_ is destroyed first during teardown.
    list_t lru_;
    std::unordered_map<std::uint16_t, typename list_t::iterator> index_;
  };

  /// Per-thread reusable FEC encoding state: bounded RS codec LRU cache plus
  /// scratch buffers that grow monotonically to the high-water mark and never
  /// shrink capacity between blocks.
  template<typename BufferDescriptor = buffer_descriptor_t>
  struct basic_encoder_state_t {
    explicit basic_encoder_state_t(std::size_t cache_capacity = rs_cache_t::default_capacity):
        rs_cache(cache_capacity) {
    }

    basic_encoder_state_t(const basic_encoder_state_t &) = delete;
    basic_encoder_state_t &operator=(const basic_encoder_state_t &) = delete;
    basic_encoder_state_t(basic_encoder_state_t &&) noexcept = default;
    basic_encoder_state_t &operator=(basic_encoder_state_t &&) noexcept = default;
    ~basic_encoder_state_t() = default;

    rs_cache_t rs_cache;
    std::vector<char> shards;
    std::vector<char> headers;
    std::vector<std::uint8_t *> shards_p;
    std::vector<BufferDescriptor> payload_buffers;
  };

  /// Non-owning view into the active FEC block stored in basic_encoder_state_t.
  /// Valid until the next call to encode() using the same encoder state.
  template<typename BufferDescriptor = buffer_descriptor_t>
  struct fec_view_t {
    std::size_t data_shards;
    std::size_t nr_shards;
    std::size_t percentage;

    std::size_t blocksize;
    std::size_t prefixsize;

    std::vector<char> &shards;
    std::vector<char> &headers;
    std::vector<std::uint8_t *> &shards_p;
    std::vector<BufferDescriptor> &payload_buffers;

    char *data(std::size_t el) {
      return reinterpret_cast<char *>(shards_p[el]);
    }

    const char *data(std::size_t el) const {
      return reinterpret_cast<const char *>(shards_p[el]);
    }

    char *prefix(std::size_t el) {
      return (prefixsize && el < nr_shards) ? (headers.data() + el * prefixsize) : nullptr;
    }

    const char *prefix(std::size_t el) const {
      return (prefixsize && el < nr_shards) ? (headers.data() + el * prefixsize) : nullptr;
    }

    std::size_t size() const noexcept {
      return nr_shards;
    }
  };

  template<typename BufferDescriptor>
  inline fec_view_t<BufferDescriptor> encode_prepared(
    basic_encoder_state_t<BufferDescriptor> &state,
    const std::string_view &payload,
    std::size_t blocksize,
    std::size_t prefixsize,
    bool pad,
    std::size_t aligned_data_shards,
    std::size_t data_shards,
    std::size_t parity_shards,
    std::size_t nr_shards,
    std::size_t fecpercentage
  ) {
    // If we need to store a zero-padded data shard, allocate that first to
    // keep the shards in order and reduce buffer fragmentation.
    const std::size_t parity_shard_offset = pad ? 1 : 0;
    state.shards.resize((parity_shard_offset + parity_shards) * blocksize);
    state.shards_p.resize(nr_shards);
    state.headers.resize(nr_shards * prefixsize);
    state.payload_buffers.clear();
    if (state.payload_buffers.capacity() < 2) {
      state.payload_buffers.reserve(2);
    }

    // Point into the payload buffer for all except the final padded data shard.
    const char *next = payload.data();
    for (std::size_t x = 0; x < aligned_data_shards; ++x) {
      state.shards_p[x] = reinterpret_cast<std::uint8_t *>(const_cast<char *>(next));
      next += blocksize;
    }
    state.payload_buffers.emplace_back(payload.data(), aligned_data_shards * blocksize);

    // If the last data shard needs to be zero-padded, we must use the shards buffer.
    if (pad) {
      state.shards_p[aligned_data_shards] = reinterpret_cast<std::uint8_t *>(state.shards.data());

      // GCC doesn't figure out that std::copy_n() can be replaced with memcpy() here
      // and ends up compiling a horribly slow element-by-element copy loop, so we
      // help it by using memcpy()/memset() directly.
      const auto copy_len = std::min<std::size_t>(blocksize, static_cast<std::size_t>((payload.data() + payload.size()) - next));
      std::memcpy(state.shards_p[aligned_data_shards], next, copy_len);
      if (copy_len < blocksize) {
        // Zero any additional space after the end of the payload.
        std::memset(state.shards_p[aligned_data_shards] + copy_len, 0, blocksize - copy_len);
      }
    }

    // Add a payload buffer describing the shard buffer.
    state.payload_buffers.emplace_back(state.shards.data(), state.shards.size());

    if (fecpercentage != 0) {
      // Point into our reusable buffer for the parity shards.
      for (std::size_t x = 0; x < parity_shards; ++x) {
        state.shards_p[data_shards + x] = reinterpret_cast<std::uint8_t *>(state.shards.data() + (parity_shard_offset + x) * blocksize);
      }

      // packets = parity_shards + data_shards
      if (auto *rs = state.rs_cache.get_or_create(data_shards, parity_shards)) {
        reed_solomon_encode(rs, state.shards_p.data(), static_cast<int>(nr_shards), static_cast<int>(blocksize));
      }
    }

    return {
      data_shards,
      nr_shards,
      fecpercentage,
      blocksize,
      prefixsize,
      state.shards,
      state.headers,
      state.shards_p,
      state.payload_buffers,
    };
  }

  template<typename BufferDescriptor>
  inline fec_view_t<BufferDescriptor> encode(
    basic_encoder_state_t<BufferDescriptor> &state,
    const std::string_view &payload,
    std::size_t blocksize,
    std::size_t fecpercentage,
    std::size_t minparityshards,
    std::size_t prefixsize
  ) {
    const auto payload_size = payload.size();

    const auto pad = payload_size % blocksize != 0;

    const auto aligned_data_shards = payload_size / blocksize;
    const auto data_shards = aligned_data_shards + (pad ? 1 : 0);
    auto parity_shards = (data_shards * fecpercentage + 99) / 100;

    // increase the FEC percentage for this frame if the parity shard minimum is not met
    if (parity_shards < minparityshards && fecpercentage != 0) {
      parity_shards = minparityshards;
      fecpercentage = (100 * parity_shards) / data_shards;
    }

    const auto nr_shards = data_shards + parity_shards;

    return encode_prepared(
      state,
      payload,
      blocksize,
      prefixsize,
      pad,
      aligned_data_shards,
      data_shards,
      parity_shards,
      nr_shards,
      fecpercentage
    );
  }
}  // namespace stream::fec
