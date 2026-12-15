//! An ordinary command influences local polling without publishing presence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cadence {
    Hot,
    Warm,
    Cool,
    Idle,
    Paused,
}
impl Cadence {
    pub fn pick(age_seconds: u64, human: bool, live: bool, online: bool, suspended: bool) -> Self {
        CadencePolicy::default().pick(
            age_seconds.saturating_mul(1000),
            human,
            live,
            online,
            suspended,
        )
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hot => "hot",
            Self::Warm => "warm",
            Self::Cool => "cool",
            Self::Idle => "idle",
            Self::Paused => "paused",
        }
    }
    pub fn delay_ms(self, failures: u32, sample: f64) -> Option<u64> {
        CadencePolicy::default().delay_ms(self, failures, sample)
    }
}
#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CadencePolicy {
    pub hot_ms: u64,
    pub warm_ms: u64,
    pub cool_ms: u64,
    pub idle_ms: u64,
    pub hot_window_ms: u64,
    pub warm_window_ms: u64,
    pub cool_window_ms: u64,
    pub failure_base_ms: u64,
    pub failure_cap_ms: u64,
    pub steady_jitter_ratio: f64,
}
impl Default for CadencePolicy {
    fn default() -> Self {
        Self {
            hot_ms: 10000,
            warm_ms: 30000,
            cool_ms: 120000,
            idle_ms: 600000,
            hot_window_ms: 300000,
            warm_window_ms: 3600000,
            cool_window_ms: 86400000,
            failure_base_ms: 2000,
            failure_cap_ms: 900000,
            steady_jitter_ratio: 0.2,
        }
    }
}
impl CadencePolicy {
    pub fn pick(
        &self,
        age_ms: u64,
        human: bool,
        live: bool,
        online: bool,
        suspended: bool,
    ) -> Cadence {
        if !online || suspended {
            Cadence::Paused
        } else if live || age_ms <= self.hot_window_ms {
            Cadence::Hot
        } else if human || age_ms <= self.warm_window_ms {
            Cadence::Warm
        } else if age_ms <= self.cool_window_ms {
            Cadence::Cool
        } else {
            Cadence::Idle
        }
    }
    pub fn interval(&self, state: Cadence) -> Option<u64> {
        match state {
            Cadence::Paused => None,
            Cadence::Hot => Some(self.hot_ms),
            Cadence::Warm => Some(self.warm_ms),
            Cadence::Cool => Some(self.cool_ms),
            Cadence::Idle => Some(self.idle_ms),
        }
    }
    pub fn backoff_ms(&self, failures: u32, sample: f64) -> u64 {
        if failures == 0 {
            return 0;
        }
        let mult = 1u64.checked_shl(failures - 1).unwrap_or(u64::MAX);
        let cap = mult
            .saturating_mul(self.failure_base_ms)
            .min(self.failure_cap_ms);
        (sample.clamp(0., 1.) * cap as f64) as u64
    }
    pub fn steady_delay(base: u64, jitter: f64, sample: f64) -> u64 {
        let ratio = jitter.clamp(0., 1.);
        ((base as f64 * (1. - ratio + sample.clamp(0., 1.) * ratio * 2.)).round() as u64).max(1)
    }
    pub fn delay_ms(&self, state: Cadence, failures: u32, sample: f64) -> Option<u64> {
        let base = self.interval(state)?;
        Some(if failures == 0 {
            Self::steady_delay(base, self.steady_jitter_ratio, sample)
        } else {
            base.saturating_add(self.backoff_ms(failures, sample))
                .min(self.failure_cap_ms)
                .max(base)
        })
    }
}
#[cfg(test)]
mod tests {
    use super::Cadence::{self, *};
    #[test]
    fn k165_activity_age() {
        assert_eq!(
            [0, 300, 301, 3600, 3601, 86400, 86401]
                .map(|n| Cadence::pick(n, false, false, true, false)),
            [Hot, Hot, Warm, Warm, Cool, Cool, Idle]
        );
    }
    #[test]
    fn k166_hot_session() {
        assert_eq!(Cadence::pick(999999, false, true, true, false), Hot)
    }
    #[test]
    fn k167_pending_human() {
        assert_eq!(Cadence::pick(999999, true, false, true, false), Warm)
    }
    #[test]
    fn k168_paused() {
        assert_eq!(Cadence::pick(0, false, true, true, true), Paused);
        assert_eq!(
            Cadence::pick(0, false, true, false, false).delay_ms(1, 0.5),
            None
        )
    }
    #[test]
    fn k169_failure_backoff() {
        assert!(Hot.delay_ms(4, 0.5) > Hot.delay_ms(0, 0.5));
        assert_eq!(Idle.delay_ms(20, 1.), Some(900000))
    }
    #[test]
    fn k170_first_failure_spread() {
        assert_eq!(Hot.delay_ms(1, 0.75), Some(11500));
        assert_eq!(Hot.delay_ms(1, 0.25), Some(10500))
    }
    #[test]
    fn k171_success_jitter() {
        assert_eq!(
            [0., 0.5, 1.].map(|n| Hot.delay_ms(0, n).unwrap()),
            [8000, 10000, 12000]
        )
    }
    #[test]
    fn k172_jitter_backoff() {
        assert_eq!(
            [0., 0.5, 1.].map(|n| Cool.delay_ms(4, n).unwrap()),
            [120000, 128000, 136000]
        )
    }
}
