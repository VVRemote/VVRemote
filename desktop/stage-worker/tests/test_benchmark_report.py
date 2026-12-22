import unittest

from benchmark_report import summarize


class SummaryTest(unittest.TestCase):
    row = {
        "scene": "test", "pass": 0, "flags": 39, "codec": 1, "samples": 100,
        "encodes": 21, "video": 20, "idrs": 1, "misses": 1, "patches": 79,
        "patch_rx": 74, "delayed_rx": 4, "peak_permille": 800,
        "p50_us": 500, "p95_us": 2000, "p99_us": 7000, "seconds": 1,
        "delivered_fps": 94, "codec_pct": 8, "graphics_pct": 4,
        "engine_us_per_encode": 3810, "mbps": 3.2, "cpu_mcycles_per_tick": 3.5,
        "snapshot_mib": 20, "copy_pct": 0.1, "processing_pct": -1,
    }

    def test_time_and_attempt_weighting(self):
        second = {**self.row, "pass": 1, "seconds": 2, "delivered_fps": 47, "codec_pct": 2,
                  "engine_us_per_encode": 2000, "graphics_pct": -1}
        result = summarize([self.row, second], 2, 100)[0]
        self.assertEqual(result["median_rate"], 70.5)
        self.assertEqual(result["updates_per_second"], 62.667)
        self.assertEqual(result["codec_pct"], 4)
        self.assertEqual(result["engine_us_per_encode"], 2905)
        self.assertEqual(result["engine_us_per_update"], 638.30)
        self.assertEqual(result["cpu_mcycles_per_input"], 3.5)
        self.assertEqual(result["snapshot_mib_per_input"], 0.2)
        self.assertIsNone(result["processing_pct"])
        self.assertEqual(result["patch_rx"], 148)
        self.assertEqual(result["delayed_rx"], 8)
        self.assertIsNone(result["graphics_pct"])

    def test_incomplete_mixed_and_duplicate_data_fail(self):
        for rows in ([self.row], [self.row, self.row],
                     [self.row, {**self.row, "pass": 1, "flags": 0}]):
            with self.assertRaises(ValueError):
                summarize(rows, 2, 100)
        with self.assertRaises(ValueError):
            summarize([self.row], 1, 100, {"test", "missing"})

    def test_deadline_and_delivery_accounting(self):
        for bad in ({"peak_permille": 801}, {"video": 33}, {"delayed_rx": 6}, {"patch_rx": 99},
                    {"delivered_fps": 98}, {"seconds": 0}, {"codec_pct": "nan"}):
            with self.assertRaises(ValueError):
                summarize([{**self.row, **bad}], 1, 100)


if __name__ == "__main__":
    unittest.main()
