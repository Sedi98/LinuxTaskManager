//! How much power a program takes, as a rough estimate. Linux measures power only for the whole
//! processor, and only root may read it, so this goes by what usually costs power: busy
//! processors, a busy GPU and disk traffic.

use crate::lang::mark;

/// Watts for one logical processor that is always busy, for the whole GPU, and for each byte a
/// second on a disk. Typical of a laptop; only the levels are shown, never these figures.
const PROCESSOR: f32 = 6.;
const GPU: f32 = 15.;
const DISK: f32 = 3. / 100e6;

/// About as long as it takes for old use to stop counting in the trend, in seconds.
const MEMORY: f64 = 60.;

/// `cpu` and `gpu` are percent of the whole machine, `disk` is bytes a second.
pub fn estimate(cpu: f32, processors: usize, gpu: f32, disk: f64) -> f32 {
    cpu / 100. * processors as f32 * PROCESSOR + gpu / 100. * GPU + disk as f32 * DISK
}

pub fn level(watts: f32) -> &'static str {
    match watts {
        ..0.25 => mark("Very low"),
        ..1. => mark("Low"),
        ..5. => mark("Moderate"),
        ..12. => mark("High"),
        _ => mark("Very high"),
    }
}

/// 0..=1, for the color: moderate use starts at a twentieth, high use at a quarter.
pub fn share(watts: f32) -> f64 {
    watts as f64 / 20.
}

/// The average of the last minutes, in which newer values count more.
#[derive(Clone, Copy, Debug, Default)]
pub struct Trend {
    sum: f64,
    weight: f64,
}

impl Trend {
    /// `value` held for `secs`. Samples can be half a second or, after a pause, hours apart.
    pub fn add(&mut self, value: f32, secs: f64) {
        let old = (-secs / MEMORY).exp();
        self.sum = self.sum * old + value as f64 * (1. - old);
        self.weight = self.weight * old + (1. - old);
    }

    pub fn value(&self) -> f32 {
        if self.weight > 0. { (self.sum / self.weight) as f32 } else { 0. }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_busy_processor_is_high_on_any_machine() {
        assert_eq!([4, 16, 64].map(|n| level(estimate(100. / n as f32, n, 0., 0.))), ["High"; 3]);
        assert_eq!(level(estimate(0., 16, 0., 0.)), "Very low");
        assert_eq!(level(estimate(0., 16, 90., 0.)), "Very high");
        assert_eq!(level(estimate(0., 16, 0., 100e6)), "Moderate");
    }

    #[test]
    fn the_trend_is_the_same_however_often_it_is_measured() {
        let after = |step: f64| {
            let mut t = Trend::default();
            assert_eq!(t.value(), 0.);
            for (value, secs) in [(10., 60.), (0., 60.)] {
                (0..(secs / step) as usize).for_each(|_| t.add(value, step));
            }
            t.value()
        };
        assert!((after(0.5) - after(4.)).abs() < 0.01 && (2. ..4.).contains(&after(1.)), "{}", after(1.));
        let mut t = Trend::default();
        t.add(8., 1.);
        assert!((t.value() - 8.).abs() < 0.001, "a new program starts at what it takes now");
        t.add(1., 3600.);
        assert!((t.value() - 1.).abs() < 0.001);
    }
}
