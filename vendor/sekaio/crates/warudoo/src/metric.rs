//! Shared timeline metrics. Times are nanoseconds, activity is a percentage.
use sekaio_debug_protocol::Sample;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Metric {
    Events,
    Systems,
    Tick,
    Types,
    Entities,
    Activity,
    Slowest,
}

impl Metric {
    pub fn value(self, s: &Sample) -> Option<f64> {
        Some(match self {
            Self::Events => s.events,
            Self::Systems => s.systems,
            Self::Tick => s.elapsed_ns,
            Self::Types => s.event_types,
            Self::Entities => s.entities,
            Self::Slowest => s.slowest_ns,
            Self::Activity => {
                return (s.registered != 0).then(|| 100. * s.systems as f64 / s.registered as f64);
            }
        } as f64)
    }

    pub fn forecast(self, s: &Sample) -> Option<f64> {
        Some(match self {
            Self::Events => s.pending,
            Self::Types => s.pending_types,
            Self::Systems => s.expected,
            _ => return None,
        } as f64)
    }

    pub fn time(self) -> bool {
        matches!(self, Self::Tick | Self::Slowest)
    }

    pub fn format(self, n: f64) -> String {
        if self.time() {
            return duration(n as u64);
        }
        match self {
            Self::Activity => format!("{n:.1}%"),
            _ if n >= 1e9 => format!("{:.1}B", n / 1e9),
            _ if n >= 1e6 => format!("{:.1}M", n / 1e6),
            _ if n >= 1e3 => format!("{:.1}k", n / 1e3),
            _ => format!("{n:.0}"),
        }
    }
}

pub fn duration(ns: u64) -> String {
    match ns {
        0..1000 => format!("{ns} ns"),
        1000..1_000_000 => format!("{:.2} µs", ns as f64 / 1e3),
        1_000_000..1_000_000_000 => format!("{:.2} ms", ns as f64 / 1e6),
        _ => format!("{:.2} s", ns as f64 / 1e9),
    }
}
