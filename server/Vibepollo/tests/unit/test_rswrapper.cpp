/**
 * @file tests/unit/test_rswrapper.cpp
 * @brief Test src/rswrapper.*
 */
extern "C" {
#include <src/rswrapper.h>
}

#include <src/video_fec.h>

#include <gtest/gtest.h>

#include <cstdint>
#include <cstring>
#include <string>
#include <string_view>
#include <vector>

namespace {
  struct ScopedRsHooks {
    static inline reed_solomon_new_t orig_new = nullptr;
    static inline reed_solomon_release_t orig_release = nullptr;
    static inline reed_solomon_encode_t orig_encode = nullptr;
    static inline int new_calls = 0;
    static inline int release_calls = 0;
    static inline bool fail_next_new = false;

    static reed_solomon *counted_new(int ds, int ps) {
      ++new_calls;
      if (fail_next_new) {
        fail_next_new = false;
        return nullptr;
      }
      return orig_new(ds, ps);
    }

    static void counted_release(reed_solomon *rs) {
      ++release_calls;
      orig_release(rs);
    }

    ScopedRsHooks() {
      orig_new = reed_solomon_new_fn;
      orig_release = reed_solomon_release_fn;
      orig_encode = reed_solomon_encode_fn;
      new_calls = 0;
      release_calls = 0;
      fail_next_new = false;
      reed_solomon_new_fn = &counted_new;
      reed_solomon_release_fn = &counted_release;
    }

    ~ScopedRsHooks() {
      reed_solomon_new_fn = orig_new;
      reed_solomon_release_fn = orig_release;
      reed_solomon_encode_fn = orig_encode;
    }
  };

  std::string make_payload(std::size_t bytes, std::uint8_t seed) {
    std::string data(bytes, '\0');
    for (std::size_t i = 0; i < bytes; ++i) {
      data[i] = static_cast<char>((i * 131u + seed * 17u + 3u) & 0xFFu);
    }
    return data;
  }

  std::vector<std::vector<std::uint8_t>> fresh_reference_encode(
    std::string_view payload,
    std::size_t blocksize,
    std::size_t data_shards,
    std::size_t parity_shards
  ) {
    const std::size_t nr_shards = data_shards + parity_shards;
    std::vector<std::vector<std::uint8_t>> shards(nr_shards, std::vector<std::uint8_t>(blocksize, 0));
    for (std::size_t i = 0; i < data_shards; ++i) {
      const std::size_t offset = i * blocksize;
      if (offset < payload.size()) {
        const std::size_t len = std::min(blocksize, payload.size() - offset);
        std::memcpy(shards[i].data(), payload.data() + offset, len);
      }
    }
    if (parity_shards > 0) {
      std::vector<std::uint8_t *> ptrs(nr_shards);
      for (std::size_t i = 0; i < nr_shards; ++i) {
        ptrs[i] = shards[i].data();
      }
      auto *rs = reed_solomon_new(static_cast<int>(data_shards), static_cast<int>(parity_shards));
      EXPECT_NE(rs, nullptr);
      if (rs) {
        EXPECT_EQ(reed_solomon_encode(rs, ptrs.data(), static_cast<int>(nr_shards), static_cast<int>(blocksize)), 0);
        reed_solomon_release(rs);
      }
    }
    return shards;
  }
}  // namespace

TEST(ReedSolomonWrapperTests, InitTest) {
  reed_solomon_init();

  // Ensure all function pointers were populated
  ASSERT_NE(reed_solomon_new, nullptr);
  ASSERT_NE(reed_solomon_release, nullptr);
  ASSERT_NE(reed_solomon_encode, nullptr);
  ASSERT_NE(reed_solomon_decode, nullptr);
}

TEST(ReedSolomonWrapperTests, EncodeTest) {
  reed_solomon_init();

  auto rs = reed_solomon_new(1, 1);
  ASSERT_NE(rs, nullptr);

  uint8_t dataShard[16] = {};
  uint8_t fecShard[16] = {};

  // If we picked the incorrect ISA in our wrapper, we should crash here
  uint8_t *shardPtrs[2] = {dataShard, fecShard};
  auto ret = reed_solomon_encode(rs, shardPtrs, 2, sizeof(dataShard));
  ASSERT_EQ(ret, 0);

  reed_solomon_release(rs);
}

TEST(VideoFecEncoderTests, CachedOutputMatchesFreshEncodeAcrossShardPairs) {
  reed_solomon_init();

  constexpr std::size_t blocksize = 1392;
  struct Case {
    std::size_t data_shards;
    std::size_t parity_shards;
    std::size_t fec_pct;
  };
  const std::vector<Case> cases {
    {10, 2, 20},
    {64, 13, 20},
    {200, 40, 20},
  };

  stream::fec::basic_encoder_state_t<> state;

  for (const auto &c : cases) {
    for (const bool padded : {false, true}) {
      for (const std::size_t prefixsize : {std::size_t {0}, std::size_t {32}}) {
        const std::size_t payload_bytes = padded ? (c.data_shards * blocksize - 37) : (c.data_shards * blocksize);
        // Run twice per configuration so both cache miss and cache hit are verified.
        for (std::uint8_t iter = 0; iter < 2; ++iter) {
          const std::string payload = make_payload(payload_bytes, static_cast<std::uint8_t>(c.data_shards + iter * 7 + (padded ? 1 : 0)));
          const auto expected = fresh_reference_encode(payload, blocksize, c.data_shards, c.parity_shards);

          auto view = stream::fec::encode(state, payload, blocksize, c.fec_pct, 0, prefixsize);
          ASSERT_EQ(view.data_shards, c.data_shards);
          ASSERT_EQ(view.size(), c.data_shards + c.parity_shards);
          ASSERT_EQ(view.percentage, c.fec_pct);
          ASSERT_EQ(view.blocksize, blocksize);
          ASSERT_EQ(view.prefixsize, prefixsize);
          ASSERT_EQ(view.payload_buffers.size(), 2u);

          for (std::size_t i = 0; i < view.size(); ++i) {
            ASSERT_EQ(std::memcmp(view.data(i), expected[i].data(), blocksize), 0)
              << "Mismatch at shard " << i << " for (" << c.data_shards << ", " << c.parity_shards
              << "), padded=" << padded << ", iter=" << int(iter);
            if (prefixsize == 0) {
              EXPECT_EQ(view.prefix(i), nullptr);
            } else {
              EXPECT_EQ(view.prefix(i), view.headers.data() + i * prefixsize);
            }
          }
        }
      }
    }
  }
}

TEST(VideoFecEncoderTests, FecPercentageZeroBypassesReedSolomonAndPreservesPadding) {
  reed_solomon_init();

  constexpr std::size_t blocksize = 1392;
  stream::fec::basic_encoder_state_t<> state;
  ScopedRsHooks hooks;

  for (const bool padded : {false, true}) {
    const std::size_t payload_bytes = padded ? (5 * blocksize - 19) : (5 * blocksize);
    const std::string payload = make_payload(payload_bytes, padded ? 9 : 4);
    const auto expected = fresh_reference_encode(payload, blocksize, 5, 0);

    auto view = stream::fec::encode(state, payload, blocksize, 0, 2, 0);
    EXPECT_EQ(view.data_shards, 5u);
    EXPECT_EQ(view.size(), 5u);
    EXPECT_EQ(view.percentage, 0u);
    EXPECT_EQ(ScopedRsHooks::new_calls, 0);
    EXPECT_EQ(state.rs_cache.size(), 0u);

    for (std::size_t i = 0; i < view.size(); ++i) {
      ASSERT_EQ(std::memcmp(view.data(i), expected[i].data(), blocksize), 0);
    }
  }
}

TEST(VideoFecEncoderTests, CacheReusesCodecsEvictsLruAndReleasesOnTeardown) {
  reed_solomon_init();

  constexpr std::size_t blocksize = 64;
  ScopedRsHooks hooks;

  {
    stream::fec::basic_encoder_state_t<> state(/*cache_capacity=*/3);
    EXPECT_EQ(state.rs_cache.capacity(), 3u);

    const std::string p10 = make_payload(10 * blocksize, 1);
    const std::string p12 = make_payload(12 * blocksize, 2);
    const std::string p15 = make_payload(15 * blocksize, 3);
    const std::string p20 = make_payload(20 * blocksize, 4);

    // Repeated calls for (10, 2) should construct the codec exactly once.
    stream::fec::encode(state, p10, blocksize, 20, 0, 0);
    stream::fec::encode(state, p10, blocksize, 20, 0, 0);
    stream::fec::encode(state, p10, blocksize, 20, 0, 0);
    EXPECT_EQ(ScopedRsHooks::new_calls, 1);
    EXPECT_EQ(ScopedRsHooks::release_calls, 0);
    EXPECT_EQ(state.rs_cache.size(), 1u);

    // Fill cache to capacity: LRU order (MRU -> LRU) becomes (15, 3), (12, 3), (10, 2).
    stream::fec::encode(state, p12, blocksize, 20, 0, 0);
    stream::fec::encode(state, p15, blocksize, 20, 0, 0);
    EXPECT_EQ(ScopedRsHooks::new_calls, 3);
    EXPECT_EQ(ScopedRsHooks::release_calls, 0);
    EXPECT_EQ(state.rs_cache.size(), 3u);

    // Touch (10, 2) so it becomes MRU; (12, 3) is now LRU.
    stream::fec::encode(state, p10, blocksize, 20, 0, 0);
    EXPECT_EQ(ScopedRsHooks::new_calls, 3);

    // Inserting (20, 4) must evict LRU (12, 3) and release it cleanly.
    stream::fec::encode(state, p20, blocksize, 20, 0, 0);
    EXPECT_EQ(ScopedRsHooks::new_calls, 4);
    EXPECT_EQ(ScopedRsHooks::release_calls, 1);
    EXPECT_EQ(state.rs_cache.size(), 3u);

    // (10, 2), (15, 3), and (20, 4) should all still be resident hits.
    stream::fec::encode(state, p10, blocksize, 20, 0, 0);
    stream::fec::encode(state, p15, blocksize, 20, 0, 0);
    stream::fec::encode(state, p20, blocksize, 20, 0, 0);
    EXPECT_EQ(ScopedRsHooks::new_calls, 4);
    EXPECT_EQ(ScopedRsHooks::release_calls, 1);

    // Null return from reed_solomon_new must not be inserted or evict an existing entry.
    ScopedRsHooks::fail_next_new = true;
    EXPECT_EQ(state.rs_cache.get_or_create(12, 3), nullptr);
    EXPECT_EQ(ScopedRsHooks::new_calls, 5);
    EXPECT_EQ(ScopedRsHooks::release_calls, 1);
    EXPECT_EQ(state.rs_cache.size(), 3u);

    // Now re-encoding (12, 3) succeeds, evicting the current LRU (10, 2).
    stream::fec::encode(state, p12, blocksize, 20, 0, 0);
    EXPECT_EQ(ScopedRsHooks::new_calls, 6);
    EXPECT_EQ(ScopedRsHooks::release_calls, 2);
    EXPECT_EQ(state.rs_cache.size(), 3u);
  }

  // Exiting scope destroys state and releases all 3 remaining cached codecs.
  EXPECT_EQ(ScopedRsHooks::release_calls, 5);
}

TEST(VideoFecEncoderTests, ScratchBuffersDoNotReallocateOnEqualOrSmallerBlocks) {
  reed_solomon_init();

  constexpr std::size_t blocksize = 1392;
  constexpr std::size_t prefixsize = 32;
  stream::fec::basic_encoder_state_t<> state;

  // Establish high-water mark with a padded (200, 40) block with encryption headers.
  const std::string max_payload = make_payload(200 * blocksize - 11, 1);
  auto initial = stream::fec::encode(state, max_payload, blocksize, 20, 0, prefixsize);
  ASSERT_EQ(initial.size(), 240u);

  const char *const shards_ptr = state.shards.data();
  const char *const headers_ptr = state.headers.data();
  const std::uint8_t *const *const shards_p_ptr = state.shards_p.data();
  const auto *const payload_bufs_ptr = state.payload_buffers.data();

  const std::size_t shards_cap = state.shards.capacity();
  const std::size_t headers_cap = state.headers.capacity();
  const std::size_t shards_p_cap = state.shards_p.capacity();
  const std::size_t payload_bufs_cap = state.payload_buffers.capacity();

  ASSERT_NE(shards_ptr, nullptr);
  ASSERT_NE(headers_ptr, nullptr);
  ASSERT_NE(shards_p_ptr, nullptr);
  ASSERT_NE(payload_bufs_ptr, nullptr);

  const std::vector<std::pair<std::size_t, std::size_t>> sequence {
    {200 * blocksize, 20},
    {64 * blocksize - 5, 20},
    {64 * blocksize, 20},
    {10 * blocksize - 1, 20},
    {10 * blocksize, 0},
    {200 * blocksize - 11, 20},
  };

  for (std::size_t round = 0; round < 5; ++round) {
    for (const auto &[bytes, pct] : sequence) {
      const std::string payload = make_payload(bytes, static_cast<std::uint8_t>(round));
      auto view = stream::fec::encode(state, payload, blocksize, pct, 0, prefixsize);
      EXPECT_EQ(view.shards.data(), shards_ptr);
      EXPECT_EQ(view.headers.data(), headers_ptr);
      EXPECT_EQ(view.shards_p.data(), shards_p_ptr);
      EXPECT_EQ(view.payload_buffers.data(), payload_bufs_ptr);
      EXPECT_EQ(state.shards.capacity(), shards_cap);
      EXPECT_EQ(state.headers.capacity(), headers_cap);
      EXPECT_EQ(state.shards_p.capacity(), shards_p_cap);
      EXPECT_EQ(state.payload_buffers.capacity(), payload_bufs_cap);
    }
  }
}

TEST(VideoFecEncoderTests, CodecFailureCannotExposeParityFromPreviousBlock) {
  reed_solomon_init();
  ScopedRsHooks hooks;
  stream::fec::basic_encoder_state_t<> state;
  const auto payload = make_payload(10 * 64 - 9, 3);
  auto first = stream::fec::encode(state, payload, 64, 10, 3, 32);
  ASSERT_EQ(first.size(), 13u);
  ASSERT_EQ(first.percentage, 30u);

  const auto check_unprotected = [&](const auto &view) {
    EXPECT_EQ(view.percentage, 0u);
    EXPECT_EQ(view.size(), 10u);
    EXPECT_EQ(view.shards_p.size(), 10u);
    EXPECT_EQ(view.headers.size(), 10u * 32);
    EXPECT_EQ(view.shards.size(), 64u);
    EXPECT_EQ(view.payload_buffers.at(1).size, 64u);
    EXPECT_EQ(std::memcmp(view.data(9), payload.data() + 9 * 64, 55), 0);
    EXPECT_TRUE(std::all_of(view.data(9) + 55, view.data(9) + 64, [](char byte) { return byte == 0; }));
  };
  ScopedRsHooks::fail_next_new = true;
  check_unprotected(stream::fec::encode(state, payload, 64, 20, 0, 32));
  reed_solomon_encode_fn = [](reed_solomon *, uint8_t **, int, int) { return -1; };
  check_unprotected(stream::fec::encode(state, payload, 64, 30, 0, 32));
  check_unprotected(stream::fec::encode(state, payload, 64, 10, DATA_SHARDS_MAX, 32));
  EXPECT_THROW(stream::fec::encode(state, payload, 0, 10, 0, 32), std::invalid_argument);
}
