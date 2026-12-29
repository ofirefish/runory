mod service;

pub(crate) use service::{parse_dashboard, METRICS_SCRIPT};
pub use service::DashboardService;
