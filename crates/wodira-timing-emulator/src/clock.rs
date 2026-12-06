//! Virtual race clock: real time (`1x`), accelerated (`5x`, `20x`, `100x`),
//! paused and stepped (RF-EMU-04).

use std::sync::Mutex;
use std::time::{Duration, Instant};

use tokio::sync::Notify;

#[derive(Debug, Clone, Copy)]
struct State {
    speed: f64,
    paused: bool,
    anchor_sim_ms: f64,
    anchor_real: Instant,
}

impl State {
    fn now(&self) -> f64 {
        if self.paused {
            self.anchor_sim_ms
        } else {
            self.anchor_sim_ms + self.anchor_real.elapsed().as_secs_f64() * 1000.0 * self.speed
        }
    }

    fn reanchor(&mut self) {
        self.anchor_sim_ms = self.now();
        self.anchor_real = Instant::now();
    }
}

pub struct VirtualClock {
    state: Mutex<State>,
    changed: Notify,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClockStatus {
    pub now_ms: i64,
    pub speed: f64,
    pub paused: bool,
}

impl VirtualClock {
    pub fn new(speed: f64, start_ms: i64) -> Self {
        Self {
            state: Mutex::new(State {
                speed: speed.max(0.01),
                paused: false,
                anchor_sim_ms: start_ms as f64,
                anchor_real: Instant::now(),
            }),
            changed: Notify::new(),
        }
    }

    pub fn now_ms(&self) -> i64 {
        self.state.lock().unwrap().now() as i64
    }

    pub fn status(&self) -> ClockStatus {
        let s = *self.state.lock().unwrap();
        ClockStatus { now_ms: s.now() as i64, speed: s.speed, paused: s.paused }
    }

    fn update(&self, f: impl FnOnce(&mut State)) {
        {
            let mut s = self.state.lock().unwrap();
            s.reanchor();
            f(&mut s);
        }
        self.changed.notify_waiters();
    }

    pub fn set_speed(&self, speed: f64) {
        self.update(|s| s.speed = speed.max(0.01));
    }

    pub fn pause(&self) {
        self.update(|s| s.paused = true);
    }

    pub fn resume(&self) {
        self.update(|s| s.paused = false);
    }

    /// Advances simulated time (typically while paused: "step").
    pub fn advance(&self, ms: i64) {
        self.update(|s| s.anchor_sim_ms += ms as f64);
    }

    /// Resolves once simulated time reaches `target_ms`, reacting to speed
    /// changes, pauses and steps while waiting.
    pub async fn sleep_until(&self, target_ms: i64) {
        loop {
            let notified = self.changed.notified();
            let (remaining_real, paused) = {
                let s = self.state.lock().unwrap();
                let remaining_sim = target_ms as f64 - s.now();
                if remaining_sim <= 0.0 {
                    return;
                }
                (Duration::from_secs_f64(remaining_sim / 1000.0 / s.speed), s.paused)
            };
            if paused {
                notified.await;
            } else {
                tokio::select! {
                    _ = tokio::time::sleep(remaining_real.min(Duration::from_millis(250))) => {}
                    _ = notified => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn accelerated_pause_and_step() {
        let clock = VirtualClock::new(100.0, 0);
        let t0 = Instant::now();
        clock.sleep_until(5_000).await; // 5 s simulated at 100x ≈ 50 ms
        assert!(t0.elapsed() < Duration::from_millis(1000));
        clock.pause();
        let frozen = clock.now_ms();
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert_eq!(clock.now_ms(), frozen);
        clock.advance(10_000);
        assert_eq!(clock.now_ms(), frozen + 10_000);
        let waiter = tokio::spawn({
            let target = frozen + 10_500;
            let clock = std::sync::Arc::new(clock);
            let c = clock.clone();
            async move {
                c.sleep_until(target).await;
            }
        });
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert!(!waiter.is_finished(), "paused clock must not advance");
        waiter.abort();
    }
}
