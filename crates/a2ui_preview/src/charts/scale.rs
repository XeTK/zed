//! Maps data values to pixel positions. Every method returns finite numbers for any input,
//! including a domain with no width, a range with no width and non-finite values.

/// A linear map from `domain` to `range`. The two ends may be in either order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LinearScale {
    pub domain: (f64, f64),
    pub range: (f64, f64),
}

impl LinearScale {
    /// A scale for `count` categories, whose indices are 0 to `count - 1`. Each index sits in the
    /// middle of an equal slot, so the first and last are half a slot in from the ends.
    pub fn for_categories(count: usize, range: (f64, f64)) -> Self {
        LinearScale {
            domain: (-0.5, count as f64 - 0.5),
            range,
        }
    }

    /// Maps `value` into the range. A domain with no width, or a value that is not finite,
    /// maps to the middle of the range, so a single point or a flat series is drawn centred.
    pub fn map(&self, value: f64) -> f64 {
        let (domain_start, domain_end) = self.domain;
        let (range_start, range_end) = self.range;
        let middle = range_start + (range_end - range_start) / 2.0;
        let domain_width = domain_end - domain_start;
        if !domain_width.is_finite() || domain_width == 0.0 {
            return finite_or(middle, range_start);
        }
        let mapped =
            range_start + (value - domain_start) / domain_width * (range_end - range_start);
        finite_or(mapped, middle)
    }

    /// Round tick values inside the domain, about `count` of them, with a step of 1, 2 or 5
    /// times a power of ten. A domain with no width gives its single value as the one tick.
    /// Returns no ticks when `count` is zero or the domain is not finite.
    pub fn nice_ticks(&self, count: usize) -> Vec<f64> {
        let (domain_start, domain_end) = self.domain;
        if count == 0 || !domain_start.is_finite() || !domain_end.is_finite() {
            return Vec::new();
        }
        let low = domain_start.min(domain_end);
        let high = domain_start.max(domain_end);
        let width = high - low;
        if width == 0.0 {
            return vec![low];
        }
        if !width.is_finite() {
            return Vec::new();
        }
        let raw_step = width / count as f64;
        let exponent = raw_step.log10().floor() as i32;
        let magnitude = 10f64.powi(exponent);
        let normalized = raw_step / magnitude;
        let nice = if normalized <= 1.0 {
            1
        } else if normalized <= 2.0 {
            2
        } else if normalized <= 5.0 {
            5
        } else {
            10
        };
        // Tolerates rounding error so that a tick sitting exactly on an end of the domain is kept.
        const STEP_TOLERANCE: f64 = 1e-9;
        let step_in_units = nice as f64 * magnitude;
        let first = (low / step_in_units - STEP_TOLERANCE).ceil();
        let last = (high / step_in_units + STEP_TOLERANCE).floor();
        // A step that is not a normal float (a subnormal domain) would divide by zero or infinity.
        if !step_in_units.is_normal() || last < first {
            return Vec::new();
        }
        let mut ticks = Vec::new();
        let mut index = first;
        while index <= last {
            ticks.push(tick_value(index as i64 * nice, exponent));
            index += 1.0;
        }
        ticks
    }
}

/// Positions of `count` equal bands across `range`, for bar charts. Each band is `padding`
/// of the step (0 to 1, the rest is the gap) and its bar sits in the middle of the step.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BandScale {
    pub count: usize,
    pub range: (f64, f64),
    pub padding: f64,
}

impl BandScale {
    pub fn step(&self) -> f64 {
        let width = (self.range.1 - self.range.0).abs();
        if self.count == 0 || !width.is_finite() {
            return 0.0;
        }
        width / self.count as f64
    }

    pub fn band_width(&self) -> f64 {
        let padding = if self.padding.is_finite() {
            self.padding.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.step() * (1.0 - padding)
    }

    /// Left edge of band `index`, or `None` when the index is out of range.
    pub fn band_start(&self, index: usize) -> Option<f64> {
        if index >= self.count {
            return None;
        }
        let padding = if self.padding.is_finite() {
            self.padding.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let direction = if self.range.1 < self.range.0 {
            -1.0
        } else {
            1.0
        };
        let step = self.step();
        let offset = index as f64 * step + step * padding / 2.0;
        Some(finite_or(self.range.0 + direction * offset, self.range.0))
    }
}

fn finite_or(value: f64, fallback: f64) -> f64 {
    if value.is_finite() { value } else { fallback }
}

/// `step * 10^exponent` is written as an integer over a power of ten, so `0.3` comes out
/// as `3 / 10` rather than `0.30000000000000004`.
fn tick_value(multiple: i64, exponent: i32) -> f64 {
    let scaled = multiple as f64;
    if exponent >= 0 {
        scaled * 10f64.powi(exponent)
    } else {
        scaled / 10f64.powi(-exponent)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_close(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 1e-9,
            "{actual} is not close to {expected}"
        );
    }

    fn linear(domain: (f64, f64), range: (f64, f64)) -> LinearScale {
        LinearScale { domain, range }
    }

    #[test]
    fn map_places_values_proportionally() {
        let scale = linear((0.0, 10.0), (0.0, 100.0));
        assert_close(scale.map(0.0), 0.0);
        assert_close(scale.map(5.0), 50.0);
        assert_close(scale.map(10.0), 100.0);
        assert_close(scale.map(-5.0), -50.0);
    }

    #[test]
    fn map_supports_reversed_domain_and_range() {
        let flipped_range = linear((0.0, 10.0), (100.0, 0.0));
        assert_close(flipped_range.map(2.0), 80.0);
        let flipped_domain = linear((10.0, 0.0), (0.0, 100.0));
        assert_close(flipped_domain.map(2.0), 80.0);
    }

    #[test]
    fn map_centres_a_domain_with_no_width() {
        let scale = linear((4.0, 4.0), (0.0, 100.0));
        assert_close(scale.map(4.0), 50.0);
        assert_close(scale.map(9.0), 50.0);
    }

    #[test]
    fn categories_sit_in_the_middle_of_their_slots() {
        let scale = LinearScale::for_categories(4, (0.0, 100.0));
        assert_close(scale.map(0.0), 12.5);
        assert_close(scale.map(3.0), 87.5);
    }

    #[test]
    fn map_returns_range_start_for_a_zero_width_range() {
        let scale = linear((0.0, 10.0), (30.0, 30.0));
        assert_close(scale.map(5.0), 30.0);
    }

    #[test]
    fn map_never_returns_non_finite_values() {
        let scale = linear((0.0, 10.0), (0.0, 100.0));
        assert_close(scale.map(f64::NAN), 50.0);
        assert_close(scale.map(f64::INFINITY), 50.0);
        let infinite_domain = linear((0.0, f64::INFINITY), (0.0, 100.0));
        assert_close(infinite_domain.map(1.0), 50.0);
        let huge_domain = linear((-f64::MAX, f64::MAX), (0.0, 100.0));
        assert!(huge_domain.map(1.0).is_finite());
    }

    #[test]
    fn nice_ticks_use_one_two_or_five_steps() {
        assert_eq!(
            linear((0.0, 10.0), (0.0, 1.0)).nice_ticks(5),
            vec![0.0, 2.0, 4.0, 6.0, 8.0, 10.0]
        );
        assert_eq!(
            linear((0.0, 1.0), (0.0, 1.0)).nice_ticks(4),
            vec![0.0, 0.5, 1.0]
        );
        assert_eq!(
            linear((0.0, 100.0), (0.0, 1.0)).nice_ticks(5),
            vec![0.0, 20.0, 40.0, 60.0, 80.0, 100.0]
        );
        assert_eq!(
            linear((0.0, 100.0), (0.0, 1.0)).nice_ticks(4),
            vec![0.0, 50.0, 100.0]
        );
        assert_eq!(
            linear((0.0, 3.0), (0.0, 1.0)).nice_ticks(3),
            vec![0.0, 1.0, 2.0, 3.0]
        );
    }

    #[test]
    fn nice_ticks_for_typical_ranges_stay_inside_the_domain() {
        let ranges = [
            (-3.0, 7.0),
            (0.2, 0.9),
            (1.0, 1234.0),
            (-98765.0, 4321.0),
            (1e-7, 3e-7),
        ];
        for domain in ranges {
            let ticks = linear(domain, (0.0, 1.0)).nice_ticks(5);
            assert!(ticks.len() >= 2, "{domain:?} gave {ticks:?}");
            for tick in &ticks {
                assert!(
                    *tick >= domain.0 - 1e-12 && *tick <= domain.1 + 1e-12,
                    "{tick} outside {domain:?}"
                );
            }
            for pair in ticks.windows(2) {
                assert!(pair[1] > pair[0], "{ticks:?} is not increasing");
            }
        }
    }

    #[test]
    fn nice_ticks_are_exact_decimals() {
        let ticks = linear((0.0, 0.3), (0.0, 1.0)).nice_ticks(3);
        assert_eq!(ticks, vec![0.0, 0.1, 0.2, 0.3]);
        assert!(ticks.iter().all(|tick| tick.to_string().len() <= 3));
    }

    #[test]
    fn nice_ticks_reversed_domain_matches_forward() {
        let forward = linear((0.0, 10.0), (0.0, 1.0)).nice_ticks(5);
        let reversed = linear((10.0, 0.0), (0.0, 1.0)).nice_ticks(5);
        assert_eq!(forward, reversed);
    }

    #[test]
    fn nice_ticks_handles_a_single_point() {
        assert_eq!(linear((7.5, 7.5), (0.0, 1.0)).nice_ticks(5), vec![7.5]);
    }

    #[test]
    fn nice_ticks_handles_all_equal_negative_values() {
        assert_eq!(linear((-4.0, -4.0), (0.0, 1.0)).nice_ticks(5), vec![-4.0]);
    }

    #[test]
    fn nice_ticks_handles_negative_values() {
        assert_eq!(
            linear((-3.0, 7.0), (0.0, 1.0)).nice_ticks(5),
            vec![-2.0, 0.0, 2.0, 4.0, 6.0]
        );
    }

    #[test]
    fn nice_ticks_handles_zero_and_empty_requests() {
        assert!(linear((0.0, 10.0), (0.0, 1.0)).nice_ticks(0).is_empty());
        assert!(
            linear((f64::NAN, 10.0), (0.0, 1.0))
                .nice_ticks(5)
                .is_empty()
        );
        assert!(
            linear((0.0, f64::INFINITY), (0.0, 1.0))
                .nice_ticks(5)
                .is_empty()
        );
    }

    #[test]
    fn nice_ticks_round_up_to_the_next_power_of_ten() {
        assert_eq!(linear((0.0, 9.0), (0.0, 1.0)).nice_ticks(1), vec![0.0]);
        assert_eq!(linear((0.0, 9.0), (0.0, 1.0)).nice_ticks(2), vec![0.0, 5.0]);
    }

    #[test]
    fn nice_ticks_are_empty_when_no_round_value_is_inside_the_domain() {
        assert!(linear((0.1, 0.4), (0.0, 1.0)).nice_ticks(1).is_empty());
    }

    #[test]
    fn nice_ticks_are_empty_for_a_width_that_overflows_or_is_subnormal() {
        assert!(
            linear((-f64::MAX, f64::MAX), (0.0, 1.0))
                .nice_ticks(5)
                .is_empty()
        );
        assert!(linear((0.0, 5e-324), (0.0, 1.0)).nice_ticks(1).is_empty());
    }

    #[test]
    fn nice_ticks_handles_very_large_and_small_magnitudes() {
        assert_eq!(
            linear((0.0, 2e9), (0.0, 1.0)).nice_ticks(4),
            vec![0.0, 5e8, 1e9, 1.5e9, 2e9]
        );
        assert_eq!(
            linear((0.0, 3e-9), (0.0, 1.0)).nice_ticks(3),
            vec![0.0, 1e-9, 2e-9, 3e-9]
        );
    }

    #[test]
    fn band_scale_splits_the_range_into_equal_bands() {
        let scale = BandScale {
            count: 4,
            range: (0.0, 100.0),
            padding: 0.2,
        };
        assert_close(scale.step(), 25.0);
        assert_close(scale.band_width(), 20.0);
        assert_close(scale.band_start(0).unwrap_or(f64::NAN), 2.5);
        assert_close(scale.band_start(3).unwrap_or(f64::NAN), 77.5);
        assert_eq!(scale.band_start(4), None);
    }

    #[test]
    fn band_scale_follows_a_reversed_range() {
        let scale = BandScale {
            count: 2,
            range: (100.0, 0.0),
            padding: 0.0,
        };
        assert_close(scale.band_start(0).unwrap_or(f64::NAN), 100.0);
        assert_close(scale.band_start(1).unwrap_or(f64::NAN), 50.0);
    }

    #[test]
    fn band_scale_never_divides_by_zero() {
        let empty = BandScale {
            count: 0,
            range: (0.0, 100.0),
            padding: 0.5,
        };
        assert_eq!(empty.band_width(), 0.0);
        assert_eq!(empty.band_start(0), None);

        let zero_width = BandScale {
            count: 3,
            range: (50.0, 50.0),
            padding: 0.5,
        };
        assert_eq!(zero_width.band_width(), 0.0);
        assert_close(zero_width.band_start(1).unwrap_or(f64::NAN), 50.0);

        let infinite = BandScale {
            count: 3,
            range: (0.0, f64::INFINITY),
            padding: 0.5,
        };
        assert_eq!(infinite.step(), 0.0);
    }

    #[test]
    fn band_scale_clamps_padding() {
        let overfull = BandScale {
            count: 2,
            range: (0.0, 10.0),
            padding: 3.0,
        };
        assert_eq!(overfull.band_width(), 0.0);
        let negative = BandScale {
            count: 2,
            range: (0.0, 10.0),
            padding: -1.0,
        };
        assert_close(negative.band_width(), 5.0);
        let not_a_number = BandScale {
            count: 2,
            range: (0.0, 10.0),
            padding: f64::NAN,
        };
        assert_close(not_a_number.band_width(), 5.0);
    }

    #[test]
    fn scenario_axis_ticks_are_round_numbers_inside_the_data() {
        assert_eq!(
            linear((-3.0, 7.0), (0.0, 1.0)).nice_ticks(5),
            vec![-2.0, 0.0, 2.0, 4.0, 6.0]
        );
    }

    #[test]
    fn scenario_a_chart_with_one_value_still_maps_to_a_finite_position() {
        assert_close(linear((7.5, 7.5), (0.0, 100.0)).map(7.5), 50.0);
    }
}
