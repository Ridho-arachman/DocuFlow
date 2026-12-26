//! Prometheus metrics for DocuFlow services.
//! Exposes HTTP request count, duration, and business counters.
//! Zero business logic — transport concern only (ARCHITECTURE.md §2).

use prometheus_client::encoding::text::encode;
use prometheus_client::metrics::counter::Counter;
use prometheus_client::metrics::histogram::Histogram;
use prometheus_client::registry::Registry;
use std::sync::{Arc, RwLock};

/// Global metrics registry.
static METRICS: std::sync::OnceLock<Arc<RwLock<Registry>>> = std::sync::OnceLock::new();

/// Get or create the global registry.
pub fn registry() -> Arc<RwLock<Registry>> {
    METRICS
        .get_or_init(|| Arc::new(RwLock::new(Registry::default())))
        .clone()
}

/// HTTP request counter (no labels — simple total).
pub struct HttpRequestCounter {
    counter: Counter,
}

impl HttpRequestCounter {
    pub fn new(registry: &mut Registry) -> Self {
        let counter = Counter::default();
        registry.register(
            "docuflow_http_requests_total",
            "Total HTTP requests",
            counter.clone(),
        );
        Self { counter }
    }

    pub fn inc(&self) {
        self.counter.inc();
    }
}

/// HTTP request duration histogram.
pub struct HttpRequestDuration {
    histogram: Histogram,
}

impl HttpRequestDuration {
    pub fn new(registry: &mut Registry) -> Self {
        let histogram = Histogram::new(
            vec![
                0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0,
            ]
            .into_iter(),
        );
        registry.register(
            "docuflow_http_request_duration_seconds",
            "HTTP request duration in seconds",
            histogram.clone(),
        );
        Self { histogram }
    }

    pub fn observe(&self, seconds: f64) {
        self.histogram.observe(seconds);
    }
}

/// Business counter for wallet operations.
pub struct WalletOpsCounter {
    counter: Counter,
}

impl WalletOpsCounter {
    pub fn new(registry: &mut Registry) -> Self {
        let counter = Counter::default();
        registry.register(
            "docuflow_wallet_ops_total",
            "Total wallet operations",
            counter.clone(),
        );
        Self { counter }
    }

    pub fn inc(&self) {
        self.counter.inc();
    }
}

/// Encode all metrics in Prometheus text format.
pub fn encode_metrics() -> String {
    let registry = registry();
    let mut buf = String::new();
    encode(&mut buf, &registry.read().unwrap()).unwrap();
    buf
}
