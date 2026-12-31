use crate::metric::Metric;
use sekaio_debug_protocol::Sample;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    io::{self, Write},
    path::Path,
    time::{Duration, Instant},
};

pub(super) const HELP: &str = "  watch [--frames N | --duration 30s] [--timeout 10s] [--json]
      [--metric events|types|systems|tick|entities|activity|slowest]
      Stream new frames with a sparkline (NDJSON with --json). Default: events, until interrupted.
  profile [--frames N | --duration 30s] [--timeout 10s] [--sort time|calls|name] [--export PATH] [--json]
      Aggregate new frames and traced systems. Default: 120 frames; maximum 100000.
      Export creates a new JSON file. Durations accept ms, s or m. Timeout limits inactivity in frame-count captures.";

const LIMIT: usize = 100_000;
const WIDTH: usize = 40;

#[derive(Debug, PartialEq)]
enum Goal {
    Live,
    Frames(u64),
    Duration(Duration),
}

struct Options<'a> {
    watch: bool,
    metric: Metric,
    goal: Goal,
    timeout: Duration,
    sort: &'a str,
    export: Option<&'a str>,
}

fn duration(s: &str) -> Result<Duration, String> {
    for (unit, factor) in [("ms", 1), ("s", 1000), ("m", 60000)] {
        if let Some(n) = s.strip_suffix(unit) {
            if let Some(ms) = n
                .parse::<u64>()
                .ok()
                .and_then(|v| v.checked_mul(factor))
                .filter(|v| *v > 0)
            {
                return Ok(Duration::from_millis(ms));
            }
            break;
        }
    }
    Err(format!(
        "invalid duration {s:?}; expected e.g. 500ms, 30s or 1m"
    ))
}

fn parse(args: &[String]) -> Result<Options<'_>, String> {
    let mut it = args.iter().map(String::as_str);
    let watch = match it.next() {
        Some("watch") => true,
        Some("profile") => false,
        _ => return Err(HELP.into()),
    };
    let mut metric = None;
    let (mut goal, mut timeout, mut sort, mut export) = (None, None, None, None);
    while let Some(flag) = it.next() {
        let mut value = || {
            it.next()
                .filter(|v| !v.is_empty() && !v.starts_with("--"))
                .ok_or_else(|| format!("missing value for {flag}"))
        };
        match flag {
            "--frames" | "--duration" if goal.is_some() => {
                return Err("specify only one of --frames or --duration".into());
            }
            "--frames" => {
                let n = value()?
                    .parse::<u64>()
                    .ok()
                    .filter(|v| *v > 0)
                    .ok_or("--frames requires a positive integer")?;
                if !watch && n > LIMIT as u64 {
                    return Err(format!("profile supports at most {LIMIT} frames"));
                }
                goal = Some(Goal::Frames(n));
            }
            "--duration" => goal = Some(Goal::Duration(duration(value()?)?)),
            "--metric" if watch && metric.is_none() => {
                metric = Some(match value()? {
                    "events" => Metric::Events,
                    "types" => Metric::Types,
                    "systems" => Metric::Systems,
                    "tick" => Metric::Tick,
                    "entities" => Metric::Entities,
                    "activity" => Metric::Activity,
                    "slowest" => Metric::Slowest,
                    _ => return Err(HELP.into()),
                });
            }
            "--timeout" if timeout.is_none() => timeout = Some(duration(value()?)?),
            "--sort" if !watch && sort.is_none() => {
                sort = Some(match value()? {
                    v @ ("time" | "calls" | "name") => v,
                    _ => return Err("--sort expects time, calls or name".into()),
                })
            }
            "--export" if !watch && export.is_none() => export = Some(value()?),
            _ => return Err(format!("unknown or duplicate option: {flag}")),
        }
    }
    Ok(Options {
        watch,
        metric: metric.unwrap_or(Metric::Events),
        goal: goal.unwrap_or(if watch { Goal::Live } else { Goal::Frames(120) }),
        timeout: timeout.unwrap_or(Duration::from_secs(10)),
        sort: sort.unwrap_or("time"),
        export,
    })
}

#[derive(Default)]
struct Timing {
    calls: u64,
    total_ns: u64,
    max_ns: u64,
}

#[derive(Default)]
struct Profile {
    samples: Vec<Sample>,
    systems: BTreeMap<(String, u64, String), Timing>,
    name_bytes: usize,
    traced: usize,
}

impl Profile {
    fn record(&mut self, mut sample: Sample) -> Result<(), String> {
        if self.samples.len() >= LIMIT {
            return Err(format!(
                "profile exceeded {LIMIT} frames; shorten the capture"
            ));
        }
        // Fold the heavy trace immediately. Retain only scalar metrics for summary percentiles.
        if let Some(trace) = sample.trace.take() {
            self.traced += 1;
            for execution in trace.executed {
                let slot = execution.system;
                let key = (slot.schedule, slot.index, slot.name);
                if !self.systems.contains_key(&key) {
                    self.name_bytes += key.0.len() + key.2.len();
                    if self.systems.len() >= 4096 || self.name_bytes > 1024 * 1024 {
                        return Err("profile system metadata limit exceeded".into());
                    }
                }
                let t = self.systems.entry(key).or_default();
                t.calls += 1;
                t.total_ns = t
                    .total_ns
                    .checked_add(execution.elapsed_ns)
                    .ok_or("system time overflow")?;
                t.max_ns = t.max_ns.max(execution.elapsed_ns);
            }
        }
        self.samples.push(sample);
        Ok(())
    }

    fn report(&self, sort: &str, gaps: u64) -> Value {
        let mut summary = super::debug::summary(&self.samples);
        summary["traced"] = json!(self.traced);
        let mut rows: Vec<_> = self.systems.iter().collect();
        rows.sort_by(|(ka, a), (kb, b)| {
            match sort {
                "calls" => b.calls.cmp(&a.calls),
                "name" => ka.2.cmp(&kb.2),
                _ => b.total_ns.cmp(&a.total_ns),
            }
            .then_with(|| ka.cmp(kb))
        });
        let systems: Vec<_> = rows
            .into_iter()
            .map(|((schedule, index, name), t)| {
                json!({
                    "schedule":schedule,"index":index,"name":name,"calls":t.calls,
                    "total_ns":t.total_ns,"mean_ns":t.total_ns/t.calls,"max_ns":t.max_ns
                })
            })
            .collect();
        json!({"frames":self.samples.len(),"first_frame":self.samples.first().map(|s|s.frame),
            "last_frame":self.samples.last().map(|s|s.frame),"gaps":gaps,"traced_frames":self.traced,
            "summary":summary,"systems":systems})
    }
}

fn sparkline(values: &VecDeque<Option<f64>>, floor: f64) -> String {
    let peak = values
        .iter()
        .flatten()
        .copied()
        .fold(floor.max(1.), f64::max);
    values
        .iter()
        .map(|v| {
            v.map_or('·', |n| {
                ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'][(n / peak * 7.).round() as usize]
            })
        })
        .collect()
}

fn line(text: &str) -> Result<(), String> {
    writeln!(io::stdout().lock(), "{text}").map_err(|e| e.to_string())
}

#[derive(Default)]
struct Cursor {
    after: u64,
    count: u64,
    gaps: u64,
}
impl Cursor {
    fn advance(&mut self, frame: u64) -> Option<u64> {
        if frame <= self.after {
            return None;
        }
        let gap = frame - self.after - 1;
        self.gaps += gap;
        self.after = frame;
        self.count += 1;
        Some(gap)
    }
}

pub(super) fn run(manifest: &Path, args: &[String], json: bool) -> Result<(), String> {
    let opts = parse(args)?;
    // Establish a watermark; retained history predates this measurement.
    let mut cursor = Cursor {
        after: super::session::poll(manifest, 0)?
            .frames
            .last()
            .map_or(0, |s| s.frame),
        ..Default::default()
    };
    let mut profile = Profile::default();
    let mut values = VecDeque::with_capacity(WIDTH);
    let start = Instant::now();
    let mut progress = start;
    let mut status = None;
    'capture: loop {
        let batch = super::session::poll(manifest, cursor.after)?;
        let state = if batch.paused {
            "paused"
        } else if batch.idle {
            "idle"
        } else {
            "running"
        };
        if opts.watch && status != Some(state) && (status.is_some() || state != "running") {
            if json {
                line(&json!({"status":state,"after":cursor.after}).to_string())?
            } else {
                line(state)?
            }
        }
        status = Some(state);
        for sample in batch.frames {
            let Some(gap) = cursor.advance(sample.frame) else {
                continue;
            };
            progress = Instant::now();
            if !opts.watch {
                profile.record(sample)?
            } else if json {
                let mut metrics = sample;
                metrics.trace = None;
                let mut row = json!(metrics);
                row.as_object_mut().unwrap().remove("trace");
                row["budget_ns"] = json!(batch.budget_ns);
                row["gap"] = json!(gap);
                row["status"] = json!(state);
                row["metric"] = json!(format!("{:?}", opts.metric).to_ascii_lowercase());
                row["value"] = json!(opts.metric.value(&metrics));
                row["next"] = json!(opts.metric.forecast(&metrics));
                line(&row.to_string())?;
            } else {
                if gap > 0 {
                    line(&format!("gap: missed {gap} frames"))?;
                    values.clear()
                }
                if values.len() == WIDTH {
                    values.pop_front();
                }
                let m = opts.metric;
                values.push_back(m.value(&sample));
                let floor = if m == Metric::Activity {
                    100.
                } else if m.time() {
                    batch.budget_ns.unwrap_or(0) as f64
                } else {
                    0.
                };
                let format_value =
                    |v: Option<f64>| v.map_or_else(|| "—".to_owned(), |v| m.format(v));
                line(&format!(
                    "#{:<7} {:8.3} ms  systems {}  events {}  {m:?} {} {} → {}",
                    sample.frame,
                    sample.elapsed_ns as f64 / 1e6,
                    sample.systems,
                    sample.events,
                    sparkline(&values, floor),
                    format_value(m.value(&sample)),
                    format_value(m.forecast(&sample))
                ))?;
            }
            if matches!(opts.goal,Goal::Frames(n) if cursor.count>=n) {
                break 'capture;
            }
        }
        let mut wait = Duration::from_millis(50);
        match opts.goal {
            Goal::Duration(d) => {
                let remaining = d.saturating_sub(start.elapsed());
                if remaining.is_zero() {
                    break;
                }
                wait = wait.min(remaining);
            }
            Goal::Frames(n) => {
                let remaining = opts.timeout.saturating_sub(progress.elapsed());
                if batch.paused || remaining.is_zero() {
                    let reason = if batch.paused {
                        "runtime paused; resume it to capture frames"
                    } else {
                        "timed out waiting for frames"
                    };
                    return Err(format!(
                        "{reason} ({state}; captured {}/{n}, gaps: {})",
                        cursor.count, cursor.gaps
                    ));
                }
                wait = wait.min(remaining);
            }
            Goal::Live => {}
        }
        std::thread::sleep(wait);
    }
    if opts.watch {
        return Ok(());
    }
    if cursor.count == 0 {
        return Err(format!(
            "no frames captured (runtime {})",
            status.unwrap_or("unknown")
        ));
    }
    let report = profile.report(opts.sort, cursor.gaps);
    if let Some(path) = opts.export {
        let bytes = serde_json::to_vec_pretty(&report).map_err(|e| e.to_string())?;
        std::fs::File::create_new(path)
            .and_then(|mut f| f.write_all(&bytes))
            .map_err(|e| format!("cannot export {path}: {e}"))?;
    }
    super::print(&report, json)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sekaio_debug_protocol::{Execution, Slot, Trace};
    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }
    #[test]
    fn options() {
        let a = args("profile --duration 30s --sort time --export out.json");
        let o = parse(&a).unwrap();
        assert_eq!(o.goal, Goal::Duration(Duration::from_secs(30)));
        assert_eq!(o.export, Some("out.json"));
        for bad in [
            "watch --frames 0",
            "profile --frames 100001",
            "profile --duration 0ms",
            "watch --duration 1s --frames 2",
            "watch --sort time",
            "profile --export",
            "profile --timeout 18446744073709551615m",
        ] {
            assert!(parse(&args(bad)).is_err(), "{bad}")
        }
    }
    #[test]
    fn missing_frames_do_not_count_toward_goal() {
        let mut c = Cursor::default();
        for f in [1, 1, 4, 3, 6] {
            c.advance(f);
        }
        assert_eq!((c.count, c.gaps, c.after), (3, 3, 6));
    }
    #[test]
    fn scale_extremes() {
        assert_eq!(
            sparkline(&VecDeque::from([Some(0.), Some(u64::MAX as f64)]), 0.),
            "▁█"
        );
        assert_eq!(sparkline(&VecDeque::from([Some(0.)]), 0.), "▁");
    }
    #[test]
    fn aggregates_by_slot_without_retaining_traces() {
        let mut p = Profile::default();
        let executed = [(0, 2), (1, 9), (0, 3)]
            .into_iter()
            .map(|(index, elapsed_ns)| Execution {
                system: Slot {
                    schedule: "update".into(),
                    index,
                    name: "same".into(),
                },
                elapsed_ns,
            })
            .collect();
        p.record(Sample {
            frame: 1,
            trace: Some(Trace {
                executed,
                ..Default::default()
            }),
            ..Default::default()
        })
        .unwrap();
        p.record(Sample {
            frame: 3,
            ..Default::default()
        })
        .unwrap();
        assert!(p.samples[0].trace.is_none());
        let report = p.report("time", 1);
        assert_eq!(report["traced_frames"], 1);
        assert_eq!(report["summary"]["traced"], 1);
        assert_eq!(report["systems"][0]["index"], 1);
        assert_eq!(report["systems"][1]["total_ns"], 5);
        assert_eq!(p.report("calls", 1)["systems"][0]["calls"], 2);
    }
}
