use sekaio_debug_protocol::{Client, Command, Frame, Sample};
use serde_json::{Value, json};

pub const HELP: &str = "  pause | resume | step [N]     Step 1–600 ticks and leave paused
  status                        Show current counts, idle state and budget
  frame [N|next]                Current snapshot, retained tick N, or next tick prediction
  entities | entity INDEX[:GENERATION]
  flow                          Observed event and task edges with cumulative counts
  tasks                         Live executor counters and recent task lifetimes
  resources | resource NAME
  stats [--last N]              Summarize all or the latest N retained ticks";

fn positive(text: &str) -> Result<usize, String> {
    text.parse::<usize>()
        .ok()
        .filter(|&n| n > 0)
        .ok_or_else(|| format!("expected a positive integer, got {text:?}"))
}

fn status(f: &Frame) -> Value {
    json!({
        "paused": f.paused, "frame": f.total_frames,
        "registered_systems": f.registered_systems, "active_systems": f.active_systems,
        "entities": f.entities.len(), "resources": f.resources.len(),
        "pending": f.pending.len(), "delivered": f.delivered.len(),
        "peak_event_count": f.peak_event_count, "total_enqueued": f.total_enqueued,
        "total_delivered": f.total_delivered
    })
}

// History is ordered but can advance or evict ticks between snapshot and poll.
fn retained(client: &mut Client, n: u64) -> Result<Option<Sample>, String> {
    let Some(after) = n.checked_sub(1) else {
        return Ok(None);
    };
    let batch = client.poll(after).map_err(|e| e.to_string())?;
    Ok(batch.frames.into_iter().next().filter(|s| s.frame == n))
}

pub fn request(client: &mut Client, args: &[String]) -> Result<Value, String> {
    use Command::{Pause, Resume, Snapshot, Step};
    let args = args.iter().map(String::as_str).collect::<Vec<_>>();
    let mut send = |cmd| client.request(cmd).map_err(|e| format!("{cmd:?}: {e}"));
    match args.as_slice() {
        ["pause"] => Ok(status(&send(Pause)?)),
        ["resume"] => Ok(status(&send(Resume)?)),
        ["flow"] => {
            let batch = client.poll(u64::MAX).map_err(|e| e.to_string())?;
            Ok(json!(batch.flow))
        }
        ["tasks"] => {
            let batch = client.poll(u64::MAX).map_err(|e| e.to_string())?;
            Ok(json!(batch.tasks))
        }
        ["status"] => {
            let mut result = status(&send(Snapshot)?);
            let driver = client.poll(u64::MAX).map_err(|e| e.to_string())?;
            result["idle"] = json!(driver.idle);
            result["budget_ns"] = json!(driver.budget_ns);
            Ok(result)
        }
        ["step"] | ["step", _] => {
            let n = positive(args.get(1).copied().unwrap_or("1"))?;
            if n > 600 {
                return Err("step count must be between 1 and 600".into());
            }
            for i in 1..n {
                send(Step).map_err(|e| format!("step {i}/{n}: {e}"))?;
            }
            let mut result = status(&send(Step).map_err(|e| format!("step {n}/{n}: {e}"))?);
            result["steps"] = json!(n);
            Ok(result)
        }
        ["frame"] => {
            let snapshot = send(Snapshot)?;
            let mut result = json!(snapshot);
            if let Some(sample) = retained(client, snapshot.total_frames)? {
                result["elapsed_ns"] = json!(sample.elapsed_ns);
            }
            Ok(result)
        }
        ["frame", "next"] => {
            let f = send(Snapshot)?;
            Ok(json!({"after": f.total_frames, "pending": f.pending, "next_tick": f.next_tick}))
        }
        ["frame", number] => {
            let n = positive(number)? as u64;
            retained(client, n)?
                .map(|s| json!(s))
                .ok_or_else(|| format!("frame {n} not found in retained history"))
        }
        ["entities"] => {
            let f = send(Snapshot)?;
            let entities = f
                .entities
                .iter()
                .map(|e| {
                    json!({
                        "index": e.index, "generation": e.generation,
                        "components": e.components.iter().map(|c| &c.name).collect::<Vec<_>>()
                    })
                })
                .collect::<Vec<_>>();
            Ok(json!({"frame": f.total_frames, "entities": entities}))
        }
        ["entity", id] => {
            let parse = |s: &str| {
                s.parse::<u32>()
                    .map_err(|_| "expected entity INDEX[:GENERATION]".to_string())
            };
            let (index, generation) = match id.split_once(':') {
                Some((i, g)) => (parse(i)?, Some(parse(g)?)),
                None => (parse(id)?, None),
            };
            let f = send(Snapshot)?;
            let entity = f
                .entities
                .iter()
                .find(|e| e.index == index && generation.is_none_or(|g| e.generation == g))
                .ok_or_else(|| format!("entity {id} not found"))?;
            Ok(json!({"frame": f.total_frames, "entity": entity}))
        }
        ["resources"] => {
            let f = send(Snapshot)?;
            Ok(
                json!({"frame": f.total_frames, "resources": f.resources.iter().map(|r| &r.name).collect::<Vec<_>>()}),
            )
        }
        ["resource", name] if !name.is_empty() => {
            let f = send(Snapshot)?;
            let exact = f.resources.iter().any(|r| r.name == *name);
            let mut matches = f.resources.iter().filter(|r| {
                r.name == *name || (!exact && r.name.rsplit("::").next() == Some(*name))
            });
            let resource = matches
                .next()
                .ok_or_else(|| format!("resource {name} not found"))?;
            if matches.next().is_some() {
                return Err(format!(
                    "ambiguous resource {name}; use a fully qualified name"
                ));
            }
            Ok(json!({"frame": f.total_frames, "resource": resource}))
        }
        ["stats"] | ["stats", "--last", _] => {
            let last = args
                .get(2)
                .map(|n| positive(n))
                .transpose()?
                .unwrap_or(usize::MAX);
            let batch = client.poll(0).map_err(|e| e.to_string())?;
            let start = batch.frames.len().saturating_sub(last);
            let mut stats = summary(&batch.frames[start..]);
            stats["paused"] = json!(batch.paused);
            stats["idle"] = json!(batch.idle);
            stats["budget_ns"] = json!(batch.budget_ns);
            Ok(stats)
        }
        _ => Err(format!("invalid runtime command or arguments\n{HELP}")),
    }
}

pub fn summary(samples: &[Sample]) -> Value {
    let metric = |field: fn(&Sample) -> u64| {
        let mut values = samples.iter().map(field).collect::<Vec<_>>();
        if values.is_empty() {
            return Value::Null;
        }
        values.sort_unstable();
        let total: u128 = values.iter().map(|&v| u128::from(v)).sum();
        let n = values.len();
        json!({"min": values[0], "max": values[n-1], "mean": total as f64 / n as f64,
            "p95": values[n-1-n/20], "total": u64::try_from(total).ok()})
    };
    json!({
        "samples": samples.len(), "first_frame": samples.first().map(|s| s.frame),
        "last_frame": samples.last().map(|s| s.frame),
        "traced": samples.iter().filter(|s| s.trace.is_some()).count(),
        "elapsed_ns": metric(|s| s.elapsed_ns), "slowest_ns": metric(|s| s.slowest_ns),
        "events": metric(|s| s.events), "event_types": metric(|s| s.event_types),
        "systems": metric(|s| s.systems), "registered": metric(|s| s.registered),
        "entities": metric(|s| s.entities), "pending": metric(|s| s.pending),
        "pending_types": metric(|s| s.pending_types), "expected": metric(|s| s.expected)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use sekaio_debug_protocol::{Batch, Endpoint, Server};
    use std::{thread, time::Duration};

    #[test]
    fn metrics_include_untraced_ticks() {
        assert_eq!(summary(&[])["samples"], 0);
        assert!(summary(&[])["elapsed_ns"].is_null());
        let samples = (1..=20)
            .map(|n| Sample {
                frame: n,
                elapsed_ns: 21 - n,
                ..Default::default()
            })
            .collect::<Vec<_>>();
        assert_eq!(
            summary(&samples)["elapsed_ns"],
            json!({"min":1,"max":20,"mean":10.5,"total":210,"p95":19})
        );
    }

    #[test]
    fn connected_commands() {
        let endpoint = Endpoint::bind().unwrap();
        let path = endpoint.path().to_owned();
        let server = thread::spawn(move || {
            let mut tick = 0;
            let mut paused = false;
            Server::connect(&path)
                .unwrap()
                .serve_with_poll(
                    |cmd| {
                        match cmd {
                            Command::Step => {
                                tick += 1;
                                paused = true;
                            }
                            Command::Pause => paused = true,
                            Command::Resume => paused = false,
                            Command::Snapshot => (),
                        }
                        Ok(serde_json::from_value(json!({
                    "paused":paused,"total_frames":tick,"registered_systems":0,"active_systems":0,
                    "entities":[{"index":0,"generation":2,"components":[]}],
                    "resources":[{"name":"test::Clock","fields":[]}],
                    "peak_event_count":0,"total_enqueued":0,"total_delivered":0,
                    "delivered":[],"pending":[],"executed":[],"next_tick":[]
                })).unwrap())
                    },
                    |after| {
                        Ok(Batch {
                            flow: Some(sekaio_debug_protocol::FlowSnapshot {
                                edges: vec![],
                                dropped: 3,
                            }),
                            tasks: Some(sekaio_debug_protocol::TaskSnapshot {
                                active: 2,
                                submitted: 2,
                                ..Default::default()
                            }),
                            idle: after == u64::MAX,
                            budget_ns: Some(1000),
                            frames: (4..=6)
                                .filter(|&n| n > after)
                                .map(|frame| Sample {
                                    frame,
                                    elapsed_ns: frame * 10,
                                    ..Default::default()
                                })
                                .collect(),
                            ..Default::default()
                        })
                    },
                )
                .unwrap();
        });
        let mut client = endpoint.accept(Duration::from_secs(5)).unwrap();
        let mut run = |line: &str| {
            request(
                &mut client,
                &line
                    .split_whitespace()
                    .map(String::from)
                    .collect::<Vec<_>>(),
            )
        };
        for invalid in [
            "step 0",
            "step 601",
            "step 2 extra",
            "resume now",
            "stats --last 0",
            "entity 0:",
            "frame 0",
        ] {
            assert!(run(invalid).is_err());
        }
        assert_eq!(run("flow").unwrap()["dropped"], 3);
        assert_eq!(run("tasks").unwrap()["active"], 2);
        assert_eq!(run("pause").unwrap()["paused"], true);
        assert_eq!(run("step 3").unwrap()["frame"], 3);
        assert_eq!(run("frame next").unwrap()["after"], 3);
        let status = run("status").unwrap();
        assert_eq!(status["frame"], 3);
        assert_eq!(status["idle"], true);
        assert_eq!(status["budget_ns"], 1000);
        assert!(run("frame").unwrap().get("elapsed_ns").is_none());
        assert_eq!(run("step").unwrap()["frame"], 4);
        assert_eq!(run("frame").unwrap()["elapsed_ns"], 40);
        assert_eq!(run("resume").unwrap()["paused"], false);
        assert!(run("entity 0:1").is_err());
        assert_eq!(run("entity 0:2").unwrap()["entity"]["generation"], 2);
        assert_eq!(
            run("resource Clock").unwrap()["resource"]["name"],
            "test::Clock"
        );
        assert!(run("frame 3").is_err());
        assert_eq!(run("frame 5").unwrap()["frame"], 5);
        assert_eq!(run("stats --last 2").unwrap()["first_frame"], 5);
        drop(client);
        server.join().unwrap();
    }
}
