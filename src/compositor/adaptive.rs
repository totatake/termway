//! Adaptive pipeline controller driven by PTY backpressure and latency telemetry.

use std::collections::VecDeque;

const MAX_HISTORY: usize = 256;

/// Configuration for the closed-loop `--adaptive` pipeline controller.
#[derive(Debug, Clone, Copy)]
pub struct AdaptiveConfig {
    pub base_fps: u32,
    pub min_fps: u32,
    pub base_jpeg_quality: u8,
    pub min_jpeg_quality: u8,
    pub base_partial_pct: u8,
    pub min_partial_pct: u8,
}

impl AdaptiveConfig {
    pub fn new(base_fps: u32, base_jpeg_quality: u8) -> Self {
        let base_fps = base_fps.clamp(1, 240);
        let base_jpeg_quality = base_jpeg_quality.clamp(1, 100);
        Self {
            base_fps,
            min_fps: (base_fps / 2).max(10).min(base_fps),
            base_jpeg_quality,
            min_jpeg_quality: base_jpeg_quality.min(45),
            base_partial_pct: 75,
            min_partial_pct: 50,
        }
    }
}

/// Telemetry window sampled by the compositor main loop.
#[derive(Debug, Clone, Copy, Default)]
pub struct AdaptiveSample {
    pub timestamp_ms: u64,
    pub tiocoutq_bytes: u64,
    pub delta_encode_stall_us: u64,
    pub delta_write_idle_us: u64,
    pub p99_encode_ms: f64,
    pub p99_write_ms: f64,
    pub delta_frames_dropped: u64,
}

/// Control decision emitted whenever parameters change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdaptiveDecision {
    pub timestamp_ms: u64,
    pub fps: u32,
    pub jpeg_quality: u8,
    pub partial_area_pct: u8,
    pub reason: &'static str,
}

/// Closed-loop controller adjusting target fps, JPEG quality, and partial-overlay
/// area threshold based on `TIOCOUTQ`, worker stalls/drops, and p99 latencies.
#[derive(Debug, Clone)]
pub struct AdaptiveController {
    config: AdaptiveConfig,
    cur_fps: u32,
    cur_jpeg_quality: u8,
    cur_partial_pct: u8,
    healthy_streak: u8,
    history: VecDeque<AdaptiveDecision>,
}

impl AdaptiveController {
    pub fn new(config: AdaptiveConfig) -> Self {
        Self {
            cur_fps: config.base_fps,
            cur_jpeg_quality: config.base_jpeg_quality,
            cur_partial_pct: config.base_partial_pct,
            config,
            healthy_streak: 0,
            history: VecDeque::new(),
        }
    }

    pub fn current_fps(&self) -> u32 {
        self.cur_fps
    }

    pub fn current_jpeg_quality(&self) -> u8 {
        self.cur_jpeg_quality
    }

    pub fn current_partial_area_pct(&self) -> u8 {
        self.cur_partial_pct
    }

    pub fn history(&self) -> &VecDeque<AdaptiveDecision> {
        &self.history
    }

    /// Evaluates one telemetry window and returns `Some(decision)` if any parameter changed.
    pub fn evaluate(&mut self, sample: &AdaptiveSample) -> Option<AdaptiveDecision> {
        let budget_ms = 1000.0 / (self.cur_fps.max(1) as f64);
        let congested = sample.tiocoutq_bytes >= 32_768
            || sample.delta_frames_dropped > 0
            || sample.delta_encode_stall_us >= 15_000
            || sample.p99_write_ms > budget_ms * 1.2
            || sample.p99_encode_ms > budget_ms * 0.9;

        if congested {
            self.healthy_streak = 0;
            let mut changed = false;
            if self.cur_jpeg_quality > self.config.min_jpeg_quality {
                self.cur_jpeg_quality = self
                    .cur_jpeg_quality
                    .saturating_sub(10)
                    .max(self.config.min_jpeg_quality);
                changed = true;
            } else if self.cur_partial_pct > self.config.min_partial_pct {
                self.cur_partial_pct = match self.cur_partial_pct {
                    76..=u8::MAX => 75,
                    61..=75 => 60,
                    _ => self.config.min_partial_pct,
                }
                .max(self.config.min_partial_pct);
                changed = true;
            } else if self.cur_fps > self.config.min_fps {
                self.cur_fps =
                    (self.cur_fps - ((self.cur_fps / 4).max(1))).max(self.config.min_fps);
                changed = true;
            }

            if changed {
                let reason = if sample.tiocoutq_bytes >= 32_768 {
                    "tiocoutq_backpressure"
                } else if sample.delta_frames_dropped > 0 {
                    "frame_drop"
                } else if sample.delta_encode_stall_us >= 15_000 {
                    "encode_stall"
                } else {
                    "p99_latency"
                };
                return Some(self.push_decision(sample.timestamp_ms, reason));
            }
            return None;
        }

        let healthy = sample.tiocoutq_bytes < 4_096
            && sample.delta_frames_dropped == 0
            && sample.delta_encode_stall_us < 2_000
            && sample.p99_write_ms < budget_ms * 0.6;

        if healthy {
            self.healthy_streak = self.healthy_streak.saturating_add(1);
            if self.healthy_streak >= 2 {
                self.healthy_streak = 0;
                let mut changed = false;
                if self.cur_fps < self.config.base_fps {
                    let step = (self.config.base_fps - self.cur_fps).clamp(1, 5);
                    self.cur_fps = (self.cur_fps + step).min(self.config.base_fps);
                    changed = true;
                } else if self.cur_partial_pct < self.config.base_partial_pct {
                    self.cur_partial_pct = match self.cur_partial_pct {
                        0..=59 => 60,
                        _ => self.config.base_partial_pct,
                    }
                    .min(self.config.base_partial_pct);
                    changed = true;
                } else if self.cur_jpeg_quality < self.config.base_jpeg_quality {
                    self.cur_jpeg_quality =
                        (self.cur_jpeg_quality + 10).min(self.config.base_jpeg_quality);
                    changed = true;
                }
                if changed {
                    return Some(self.push_decision(sample.timestamp_ms, "recovery"));
                }
            }
        } else {
            self.healthy_streak = 0;
        }

        None
    }

    fn push_decision(&mut self, timestamp_ms: u64, reason: &'static str) -> AdaptiveDecision {
        let decision = AdaptiveDecision {
            timestamp_ms,
            fps: self.cur_fps,
            jpeg_quality: self.cur_jpeg_quality,
            partial_area_pct: self.cur_partial_pct,
            reason,
        };
        if self.history.len() >= MAX_HISTORY {
            self.history.pop_front();
        }
        self.history.push_back(decision);
        decision
    }

    /// Serializes decision history as a compact JSON array for `--profile` reports.
    pub fn history_json(&self) -> String {
        let mut out = String::from("[");
        for (i, d) in self.history.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push_str(&format!(
                r#"{{"ts_ms":{},"fps":{},"jpeg_quality":{},"partial_pct":{},"reason":"{}"}}"#,
                d.timestamp_ms, d.fps, d.jpeg_quality, d.partial_area_pct, d.reason
            ));
        }
        out.push(']');
        out
    }
}
