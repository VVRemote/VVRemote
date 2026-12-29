use super::filters;
use serde_json::{Value, json};
use std::collections::VecDeque;

pub(super) type Files = Vec<(&'static str, Vec<u8>)>;
const MAX_SAMPLES: usize = 3600;
const MAX_BYTES: usize = 16 * 1024 * 1024;

pub(super) struct Raw {
    pub diag: Option<Value>,
    pub telemetry: Option<Value>,
    pub network: Option<Value>,
}

#[derive(Default)]
struct Row {
    media: Vec<u8>,
    network: Vec<u8>,
    controller: Vec<u8>,
    gpu: Vec<u8>,
    display: Vec<u8>,
}

impl Row {
    fn len(&self) -> usize {
        self.media.len()
            + self.network.len()
            + self.controller.len()
            + self.gpu.len()
            + self.display.len()
    }
}

fn line(v: Value) -> Vec<u8> {
    let mut out = v.to_string().into_bytes();
    out.push(b'\n');
    out
}

pub(super) fn snapshot(raw: &Raw) -> Value {
    let Some(d) = &raw.diag else {
        return json!({"host_available":false});
    };
    let gpu = &d["gpu_debug"];
    json!({
        "host_available":true, "host":filters::host(d),
        "gpu":filters::gpu(gpu), "system":filters::system(&gpu["system"])
    })
}

#[derive(Default)]
pub(super) struct Timeline {
    rows: VecDeque<Row>,
    bytes: usize,
    last_video: Option<u64>,
    last_network: Option<(u64, u64)>,
    last_controller: Option<(u64, u64)>,
    pub count: u64,
    pub truncated: bool,
}

impl Timeline {
    pub fn add(&mut self, raw: &Raw, start: u64, elapsed: u64, controller: &str) {
        let mut row = Row::default();
        let telemetry = raw.telemetry.as_ref().map(filters::telemetry);
        row.media = line(json!({"elapsed_ms":elapsed,"telemetry":telemetry}));
        if let Some(gpu) = raw.diag.as_ref().and_then(|d| d.get("gpu_debug")) {
            if let Some(system) = gpu.get("system").filter(|v| v.is_object()) {
                row.display = line(json!({"elapsed_ms":elapsed,"system":filters::system(system)}));
            }
            let mut measurements = vec![];
            for sample in gpu["samples"].as_array().into_iter().flatten().take(60) {
                let Some(id) = sample["sample_id"].as_u64() else {
                    continue;
                };
                if Some(id) != self.last_video
                    && sample["age_ms"].as_u64().is_some_and(|age| age <= elapsed)
                {
                    self.last_video = Some(id);
                    measurements.push(filters::sample(sample));
                }
            }
            row.gpu = line(
                json!({"elapsed_ms":elapsed,"pipeline":filters::gpu(gpu),"samples":measurements}),
            );
        }
        let end = start.saturating_add(elapsed);
        for pair in new_pairs(controller, None, start, end, &mut self.last_controller) {
            row.controller.extend(line(pair));
        }
        if let Some(n) = &raw.network {
            let pairs = new_pairs(
                n["jsonl"].as_str().unwrap_or_default(),
                n.get("latest"),
                start,
                end,
                &mut self.last_network,
            );
            row.network = line(json!({"elapsed_ms":elapsed,"active":n["active"].as_bool(),
                "available":n["available"].as_bool(),"pairs":pairs}));
        }
        self.count += 1;
        self.bytes += row.len();
        self.rows.push_back(row);
        while self.rows.len() > MAX_SAMPLES || self.bytes > MAX_BYTES {
            let Some(drop) = self.rows.pop_front() else {
                break;
            };
            self.bytes -= drop.len();
            self.truncated = true;
        }
    }

    pub fn finish(self, start: u64, end: u64, first: Value, last: Value, system: Value) -> Files {
        let meta = json!({"schema":1,"version":env!("CARGO_PKG_VERSION"),"os":std::env::consts::OS,
            "arch":std::env::consts::ARCH,"started_utc_ms":start,"ended_utc_ms":end,
            "sample_count":self.count,"samples_kept":self.rows.len(),"truncated":self.truncated,
            "network_debug":"Only previously enabled network diagnostics; empty files mean no samples.",
            "render_request":{"0":"system default","1":"driver accepted","2":"driver rejected",
               "3":"existing display or unknown topology","4":"driver preference","5":"unsupported OS"},
            "timing":"Times are relative to capture start unless marked UTC. Media counters reset per stream."});
        let (mut gpu, mut media, mut network) = (vec![], vec![], vec![]);
        let mut display = vec![];
        let mut controller = vec![];
        for row in self.rows {
            gpu.extend(row.gpu);
            media.extend(row.media);
            network.extend(row.network);
            display.extend(row.display);
            controller.extend(row.controller);
        }
        let mut files = vec![
            ("manifest.json", line(meta)),
            (
                "01_system/os_and_drivers.json",
                line(
                    json!({"status":system["status"],"drivers":system["drivers"],
                "drivers_available":system["drivers_available"],"os_build":system["os_build"],"os_revision":system["os_revision"],
                "gpu_counters_available":system["gpu_counters_available"],"gpu_engines_at_export":system["gpu_engines_at_export"]}),
                ),
            ),
            (
                "02_display/start.json",
                line(json!({"gpu":first["gpu"],"system":first["system"]})),
            ),
            (
                "02_display/end.json",
                line(json!({"gpu":last["gpu"],"system":last["system"]})),
            ),
            ("02_display/topology_and_memory.jsonl", display),
            ("03_media/gpu_and_capture.jsonl", gpu),
            ("03_media/frame_metrics.jsonl", media),
            (
                "03_media/host.json",
                line(json!({"start":first["host"],"end":last["host"],
                "available_at_start":first["host_available"],"available_at_end":last["host_available"]})),
            ),
            ("04_network/host.jsonl", network),
            ("04_network/controller.jsonl", controller),
            (
                "05_events/display_and_application.json",
                line(json!({"sources":system["event_sources"],"events":system["events"]})),
            ),
        ];
        files.push(("README.txt",concat!(
            "VV Remote diagnostics / VV远程诊断日志\n",
            "01 System and drivers / 系统与驱动\n02 Display and GPU snapshots / 显示与显卡快照\n",
            "03 Capture, encoding and audio / 采集、编码和音频\n04 Network / 网络\n05 Events / 异常事件\n",
            "JSONL files contain one record per line. Empty or null means unavailable, not zero.\n",
            "JSONL 每行一条记录。空文件或 null 表示缺少数据。计数器在重新连接时可能重置。\n",
            "GPU usage is a snapshot at export. / GPU 引擎占用为导出时的快照。\n"
        ).as_bytes().to_vec()));
        files
    }
}

// Read each journal in chronological order. A short burst can have several
// reports between UI polls, so retain all new records, including the tail.
pub(super) fn new_pairs(
    raw: &str,
    latest: Option<&Value>,
    start: u64,
    end: u64,
    last: &mut Option<(u64, u64)>,
) -> Vec<Value> {
    let history = raw
        .lines()
        .take(120)
        .filter_map(|l| serde_json::from_str::<Value>(l).ok());
    history
        .chain(latest.cloned())
        .filter_map(|v| {
            let key = (v["utc_ms"].as_u64()?, v["sample"].as_u64()?);
            if !(start..=end).contains(&key.0) || last.is_some_and(|prev| prev >= key) {
                return None;
            }
            let safe = filters::network(&v)?;
            *last = Some(key);
            Some(safe)
        })
        .collect()
}
