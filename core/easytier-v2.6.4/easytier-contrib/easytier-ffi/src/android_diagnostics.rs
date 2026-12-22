use std::collections::VecDeque;
use std::ffi::{CString, c_int};
use std::panic::{AssertUnwindSafe, catch_unwind};
#[cfg(unix)]
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::sync::{Mutex, RwLock};
use std::time::Instant;

use easytier::{
    chrono::{SecondsFormat, Utc},
    regex::Regex,
    tracing::{self, Event as TracingEvent, Level, Subscriber, field::Visit},
    tracing_subscriber::{
        Layer,
        layer::{Context as LayerContext, SubscriberExt},
        util::SubscriberInitExt,
    },
};
use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};

pub const DIAG_LEVEL_INFO: c_int = 1;
pub const DIAG_LEVEL_WARN: c_int = 2;
pub const DIAG_LEVEL_ERROR: c_int = 3;

pub(crate) const DIAGNOSTIC_RING_CAPACITY: usize = 256;

pub(crate) static PROCESS_BOOT_MONO: Lazy<Instant> = Lazy::new(Instant::now);
pub(crate) static MIN_DIAG_LEVEL: AtomicI32 = AtomicI32::new(DIAG_LEVEL_INFO);
static TRACING_INSTALLED: AtomicBool = AtomicBool::new(false);

/// Monotonic epoch incremented on process boot or explicit diagnostic ring reset so Java
/// `EasyTierLogBridge` deterministically detects cursor rollback / native resets without losing events.
static RING_EPOCH: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagnosticEvent {
    pub seq: u64,
    pub ts_epoch_ms: i64,
    pub ts_utc: String,
    pub mono_ms: u64,
    pub level: String,
    pub source: String,
    pub code: i32,
    pub code_name: String,
    pub tag: String,
    pub instance: String,
    pub thread: String,
    pub message: String,
}

#[derive(Debug, Serialize)]
pub(crate) struct DiagnosticBatchResponse {
    pub ring_epoch: u64,
    pub latest_seq: u64,
    pub ring_head_seq: u64,
    pub has_more: bool,
    pub dropped: u64,
    pub events: Vec<DiagnosticEvent>,
}

pub(crate) struct DiagnosticRing {
    next_seq: AtomicU64,
    events: Mutex<VecDeque<DiagnosticEvent>>,
}

impl DiagnosticRing {
    fn new() -> Self {
        Self {
            next_seq: AtomicU64::new(1),
            events: Mutex::new(VecDeque::with_capacity(DIAGNOSTIC_RING_CAPACITY)),
        }
    }

    pub(crate) fn bump_epoch(&self) -> u64 {
        RING_EPOCH.fetch_add(1, Ordering::AcqRel) + 1
    }

    pub(crate) fn push(
        &self,
        level_num: c_int,
        level: &str,
        source: &str,
        code: i32,
        code_name: &str,
        tag: &str,
        instance: &str,
        raw_message: &str,
    ) -> DiagnosticEvent {
        let now = Utc::now();
        let seq = self.next_seq.fetch_add(1, Ordering::Relaxed);
        let thread_name = std::thread::current()
            .name()
            .unwrap_or("unnamed")
            .to_string();
        let clean_msg = SecretRedactor::redact(raw_message).replace('\0', " ");

        let event = DiagnosticEvent {
            seq,
            ts_epoch_ms: now.timestamp_millis(),
            ts_utc: now.to_rfc3339_opts(SecondsFormat::Millis, true),
            mono_ms: PROCESS_BOOT_MONO.elapsed().as_millis() as u64,
            level: level.to_string(),
            source: source.to_string(),
            code,
            code_name: code_name.to_string(),
            tag: tag.to_string(),
            instance: instance.to_string(),
            thread: thread_name,
            message: clean_msg,
        };

        if level_num >= MIN_DIAG_LEVEL.load(Ordering::Relaxed) {
            let mut guard = match self.events.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            if guard.len() >= DIAGNOSTIC_RING_CAPACITY {
                guard.pop_front();
            }
            guard.push_back(event.clone());
        }
        event
    }

    pub(crate) fn collect(&self, since_seq: u64, max_events: usize) -> DiagnosticBatchResponse {
        let limit = max_events.clamp(1, DIAGNOSTIC_RING_CAPACITY);
        let ring_epoch = RING_EPOCH.load(Ordering::Acquire);
        let guard = match self.events.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        let ring_head_seq = guard
            .back()
            .map(|e| e.seq)
            .unwrap_or_else(|| self.next_seq.load(Ordering::Relaxed).saturating_sub(1));

        // Detect cursor ahead of ring_head_seq (caller held stale cursor across reset/restart)
        let effective_since = if since_seq > ring_head_seq { 0 } else { since_seq };

        let dropped = match guard.front() {
            Some(first) if first.seq > effective_since.saturating_add(1) => {
                first.seq - (effective_since + 1)
            }
            _ => 0,
        };
        let events: Vec<DiagnosticEvent> = guard
            .iter()
            .filter(|e| e.seq > effective_since)
            .take(limit)
            .cloned()
            .collect();
        let latest_seq = match events.last() {
            Some(last_ev) => last_ev.seq,
            None => ring_head_seq.max(effective_since),
        };
        let has_more = latest_seq < ring_head_seq;
        DiagnosticBatchResponse {
            ring_epoch,
            latest_seq,
            ring_head_seq,
            has_more,
            dropped,
            events,
        }
    }

    pub(crate) fn clear(&self) {
        let mut guard = match self.events.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        guard.clear();
        let _ = self.bump_epoch();
    }
}

pub(crate) static DIAGNOSTIC_RING: Lazy<DiagnosticRing> = Lazy::new(DiagnosticRing::new);
pub(crate) static ERROR_MSG: Lazy<Mutex<String>> = Lazy::new(|| Mutex::new(String::new()));
pub(crate) static LAST_ERROR_EVENT: Lazy<Mutex<Option<DiagnosticEvent>>> =
    Lazy::new(|| Mutex::new(None));

pub(crate) struct SecretRedactor;

static ACTIVE_SECRETS: Lazy<RwLock<Vec<String>>> = Lazy::new(|| RwLock::new(Vec::new()));

static SECRET_KV_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r#"(?i)\b(network_secret|local_private_key|group_secret|private_key|passphrase|password|secret|token)\b(\s*[:=]\s*)("""[\s\S]*?"""|'''[\s\S]*?'''|"(?:[^"\\]|\\.)*"|'[^'\r\n]*'|[^\s,;\]\}]+)"#,
    )
    .expect("valid secret kv regex")
});

static URI_USERINFO_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"([A-Za-z][A-Za-z0-9+.-]*://)(?:([^/\s:@'"]+):([^@\s/'"]+)|([^/\s:@'"]+))(@)"#)
        .expect("valid uri userinfo regex")
});

static SECRET_EXTRACT_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        "^(?im)(?:\\s*(?:[A-Za-z0-9_.-]+\\.)?|.*[\"\\s,{])(network_secret|local_private_key|group_secret|private_key|passphrase|password|secret|token)\"?\\s*[:=]\\s*(?:\"\"\"([\\s\\S]*?)\"\"\"|'''([\\s\\S]*?)'''|\"((?:[^\"\\\\]|\\\\.)*)\"|'([^'\\r\\n]*)'|([^\\s#,\\]\\}]+))",
    )
    .expect("valid secret extract regex")
});

impl SecretRedactor {
    fn push_secret_variants(target: &mut Vec<String>, raw: &str) {
        let trimmed = raw.trim();
        if trimmed.len() < 3 || trimmed == "***" {
            return;
        }
        let unescaped = trimmed.replace("\\\"", "\"").replace("\\\\", "\\");
        let escaped = unescaped.replace('\\', "\\\\").replace('"', "\\\"");
        for candidate in [trimmed.to_string(), unescaped, escaped] {
            if candidate.len() >= 3 && candidate != "***" {
                if let Some(pos) = target.iter().position(|x| x == &candidate) {
                    target.remove(pos);
                }
                target.push(candidate);
            }
        }
    }

    pub(crate) fn register_literal_secret(secret: &str) {
        let trimmed = secret.trim();
        if trimmed.len() < 3 || trimmed == "***" {
            return;
        }
        let mut guard = match ACTIVE_SECRETS.write() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        Self::push_secret_variants(&mut guard, trimmed);
        if guard.len() > 48 {
            let excess = guard.len() - 48;
            guard.drain(0..excess);
        }
    }

    pub(crate) fn register_from_toml(toml_text: &str) {
        let mut discovered = Vec::new();
        for caps in SECRET_EXTRACT_RE.captures_iter(toml_text) {
            for idx in 2..=6 {
                if let Some(m) = caps.get(idx) {
                    let val = m.as_str().trim();
                    if val.len() >= 3 && val != "***" {
                        discovered.push(val.to_string());
                    }
                }
            }
        }
        for caps in URI_USERINFO_RE.captures_iter(toml_text) {
            for idx in [3usize, 4usize] {
                if let Some(m) = caps.get(idx) {
                    let val = m.as_str().trim();
                    if val.len() >= 3 && val != "***" {
                        discovered.push(val.to_string());
                    }
                }
            }
        }
        if discovered.is_empty() {
            return;
        }
        let mut guard = match ACTIVE_SECRETS.write() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        for s in discovered {
            Self::push_secret_variants(&mut guard, &s);
        }
        if guard.len() > 48 {
            let excess = guard.len() - 48;
            guard.drain(0..excess);
        }
    }

    pub fn redact(input: &str) -> String {
        if input.is_empty() {
            return String::new();
        }
        let step1 = SECRET_KV_RE.replace_all(input, "$1$2\"***\"");
        let mut out = URI_USERINFO_RE
            .replace_all(&step1, |caps: &easytier::regex::Captures| {
                let scheme = caps.get(1).map(|m| m.as_str()).unwrap_or("");
                if let Some(user) = caps.get(2) {
                    format!("{}{}:***@", scheme, user.as_str())
                } else {
                    format!("{}***@", scheme)
                }
            })
            .into_owned();
        let mut ordered_secrets: Vec<String> = {
            let guard = match ACTIVE_SECRETS.read() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            guard.clone()
        };
        ordered_secrets.sort_by(|a, b| b.len().cmp(&a.len()));
        for secret in ordered_secrets.iter() {
            if secret.len() >= 3 && out.contains(secret.as_str()) {
                out = out.replace(secret.as_str(), "***");
            }
        }
        out
    }
}

struct FfiTracingVisitor {
    message: String,
    fields: Vec<String>,
}

impl FfiTracingVisitor {
    fn new() -> Self {
        Self {
            message: String::new(),
            fields: Vec::new(),
        }
    }

    fn finish(self) -> String {
        if self.fields.is_empty() {
            self.message
        } else if self.message.is_empty() {
            self.fields.join(" ")
        } else {
            format!("{} ({})", self.message, self.fields.join(", "))
        }
    }
}

impl Visit for FfiTracingVisitor {
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        if field.name() == "message" {
            self.message = value.to_string();
        } else {
            self.fields.push(format!("{}={}", field.name(), value));
        }
    }

    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.message = format!("{:?}", value);
        } else {
            self.fields.push(format!("{}={:?}", field.name(), value));
        }
    }
}

struct FfiDiagnosticTracingLayer;

impl<S: Subscriber> Layer<S> for FfiDiagnosticTracingLayer {
    fn on_event(&self, event: &TracingEvent<'_>, _ctx: LayerContext<'_, S>) {
        let meta = event.metadata();
        let (lvl_num, lvl_str, code, code_name) = match *meta.level() {
            Level::ERROR => (DIAG_LEVEL_ERROR, "ERROR", 3001, "ET_CORE_TRACING_ERROR"),
            Level::WARN => (DIAG_LEVEL_WARN, "WARN", 3002, "ET_CORE_TRACING_WARN"),
            _ => return,
        };
        let mut visitor = FfiTracingVisitor::new();
        event.record(&mut visitor);
        let msg = visitor.finish();
        if msg.is_empty() {
            return;
        }
        DIAGNOSTIC_RING.push(
            lvl_num,
            lvl_str,
            "tracing",
            code,
            code_name,
            meta.target(),
            "",
            &msg,
        );
    }
}

fn ensure_sigpipe_ignored() {
    #[cfg(unix)]
    unsafe {
        use easytier::nix::libc::{SIG_DFL, SIG_IGN, SIGPIPE, sigaction};
        let mut old_act: sigaction = std::mem::zeroed();
        if sigaction(SIGPIPE, ptr::null(), &mut old_act) == 0 && old_act.sa_sigaction == SIG_DFL {
            let mut new_act: sigaction = old_act;
            new_act.sa_sigaction = SIG_IGN;
            let _ = sigaction(SIGPIPE, &new_act, ptr::null_mut());
        }
    }
}

fn ensure_crypto_provider_initialized() {
    easytier::tunnel::insecure_tls::init_crypto_provider();
}

pub fn init_native_diagnostics_internal(min_level: c_int) -> c_int {
    let clamped = min_level.clamp(DIAG_LEVEL_INFO, DIAG_LEVEL_ERROR);
    MIN_DIAG_LEVEL.store(clamped, Ordering::Relaxed);
    let _ = Lazy::force(&PROCESS_BOOT_MONO);
    ensure_sigpipe_ignored();
    ensure_crypto_provider_initialized();

    if !TRACING_INSTALLED.swap(true, Ordering::SeqCst) {
        let _ = easytier::tracing_subscriber::registry()
            .with(FfiDiagnosticTracingLayer)
            .try_init();
    }
    0
}

pub(crate) fn record_ffi_error(code: i32, code_name: &str, tag: &str, instance: &str, msg: &str) {
    let ev = DIAGNOSTIC_RING.push(
        DIAG_LEVEL_ERROR,
        "ERROR",
        "ffi",
        code,
        code_name,
        tag,
        instance,
        msg,
    );
    if let Ok(mut guard) = ERROR_MSG.lock() {
        *guard = ev.message.clone();
    }
    if let Ok(mut guard) = LAST_ERROR_EVENT.lock() {
        *guard = Some(ev);
    }
}

pub fn set_error_msg(msg: &str) {
    record_ffi_error(1000, "ET_FFI_ERROR", "ffi", "", msg);
}

pub(crate) fn make_safe_cstring(s: &str) -> CString {
    match CString::new(s) {
        Ok(c) => c,
        Err(_) => CString::new(s.replace('\0', " ")).unwrap_or_default(),
    }
}

fn panic_payload_to_string(payload: Box<dyn std::any::Any + Send>) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "unexpected internal Rust panic".to_string()
    }
}

pub(crate) fn guard_ffi_int<F: FnOnce() -> c_int>(label: &str, f: F) -> c_int {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(code) => code,
        Err(payload) => {
            let msg = format!("{} panicked: {}", label, panic_payload_to_string(payload));
            record_ffi_error(1999, "ET_FFI_PANIC", label, "", &msg);
            -1
        }
    }
}
