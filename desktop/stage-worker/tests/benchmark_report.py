"""Audit and summarize bench_stream_experiments CSV without hiding missing runs."""
import argparse
import csv
import json
import math
import statistics
from collections import defaultdict
from pathlib import Path


COUNTERS = ("pass", "flags", "codec", "samples", "encodes", "video", "idrs", "patches",
            "patch_rx", "misses", "peak_permille", "p50_us", "p95_us", "p99_us")
RATES = ("seconds", "delivered_fps", "codec_pct", "graphics_pct", "copy_pct", "processing_pct",
         "mbps", "engine_us_per_encode", "cpu_mcycles_per_tick", "snapshot_mib")


def parse(row):
    if not row.get("scene") or None in row:
        raise ValueError("missing scene or unexpected columns")
    item = {name: int(row[name]) for name in COUNTERS}
    item.update({name: float(row[name]) for name in RATES})
    item["scene"] = row["scene"]
    item["delayed_rx"] = int(row["delayed_rx"]) if "delayed_rx" in row else None
    if any(item[x] < 0 for x in COUNTERS) or not all(math.isfinite(item[x]) for x in RATES):
        raise ValueError("invalid numeric measurement")
    if item["peak_permille"] > 800:
        raise ValueError("admitted frame exceeded 80% of its interval")
    if not (item["idrs"] <= item["video"] <= item["encodes"] <= item["samples"]):
        raise ValueError("inconsistent video counts")
    if item["patch_rx"] + (item["delayed_rx"] or 0) > item["patches"] or (item["delayed_rx"] or 0) < 0:
        raise ValueError("inconsistent patch counts")
    if item["patches"] + item["video"] + item["misses"] > item["samples"]:
        raise ValueError("more decisions than input frames")
    if not item["p50_us"] <= item["p95_us"] <= item["p99_us"]:
        raise ValueError("invalid time percentiles")
    seconds = item["seconds"]
    if seconds <= 0 or item["samples"] == 0 or item["mbps"] < 0:
        raise ValueError("invalid interval, sample count or rate")
    delivered = item["video"] + item["patch_rx"]
    # Times and rates are rounded to four and three decimals respectively.
    if abs(item["delivered_fps"] * seconds - delivered) > 0.00051 * seconds + 0.000051 * item["delivered_fps"]:
        raise ValueError("rate disagrees with delivered counts")
    return item


def summarize(records, rounds, samples, expected=None):
    groups = defaultdict(dict)
    for raw in records:
        item = parse(raw)
        group = groups[item["scene"]]
        if item["pass"] in group or item["samples"] != samples:
            raise ValueError(f"duplicate round or wrong sample count in {item['scene']}")
        group[item["pass"]] = item
    if not groups or (expected is not None and set(groups) != set(expected)):
        raise ValueError("missing or unexpected scenes")
    output = []
    for scene, trials in sorted(groups.items()):
        if set(trials) != set(range(rounds)):
            raise ValueError(f"incomplete or extra rounds in {scene}")
        rows = list(trials.values())
        if len({(r["flags"], r["codec"]) for r in rows}) != 1:
            raise ValueError(f"mixed settings in {scene}")
        total = lambda key: sum(r[key] for r in rows)
        duration = total("seconds")

        def weighted(metric, weight):
            valid = [r for r in rows if r[weight] > 0]
            if not valid or any(r[metric] < 0 for r in valid):
                return None
            return round(sum(r[metric] * r[weight] for r in valid) / total(weight), 4)

        rates = [r["delivered_fps"] for r in rows]
        updates = total("video") + total("patch_rx")
        engine_us = sum(r["codec_pct"] * r["seconds"] * 10_000 for r in rows)
        measured = all(r["codec_pct"] >= 0 for r in rows)
        output.append({
            "scene": scene, "flags": rows[0]["flags"], "codec": rows[0]["codec"],
            "rounds": rounds, "inputs": total("samples"), "encodes": total("encodes"),
            "video": total("video"), "patches": total("patches"), "patch_rx": total("patch_rx"),
            "delayed_rx": None if any(r["delayed_rx"] is None for r in rows) else total("delayed_rx"),
            "misses": total("misses"), "idrs": total("idrs"), "seconds": round(duration, 4),
            "updates_per_second": round(updates / duration, 3),
            "median_rate": statistics.median(rates), "minimum_rate": min(rates), "maximum_rate": max(rates),
            "peak_permille": max(r["peak_permille"] for r in rows),
            "median_of_run_p95_us": statistics.median(r["p95_us"] for r in rows),
            "codec_pct": weighted("codec_pct", "seconds"), "graphics_pct": weighted("graphics_pct", "seconds"),
            "copy_pct": weighted("copy_pct", "seconds"), "processing_pct": weighted("processing_pct", "seconds"),
            "engine_us_per_encode": weighted("engine_us_per_encode", "encodes"),
            "engine_us_per_update": round(engine_us / updates, 2) if measured and updates else None,
            "cpu_mcycles_per_input": weighted("cpu_mcycles_per_tick", "samples"),
            "snapshot_mib_per_input": round(total("snapshot_mib") / total("samples"), 5),
            "mbps": weighted("mbps", "seconds"),
        })
    return output


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("file", type=Path)
    cli.add_argument("--rounds", type=int, required=True)
    cli.add_argument("--samples", type=int, required=True)
    cli.add_argument("--scenes", help="Comma-separated expected scene list")
    args = cli.parse_args()
    expected = args.scenes.split(",") if args.scenes else None
    with args.file.open(encoding="utf-8-sig", newline="") as stream:
        try:
            out = summarize(csv.DictReader(stream), args.rounds, args.samples, expected)
        except (KeyError, TypeError, ValueError) as error:
            cli.error(str(error))
    print(json.dumps(out, indent=2, ensure_ascii=False, allow_nan=False))


if __name__ == "__main__":
    main()
