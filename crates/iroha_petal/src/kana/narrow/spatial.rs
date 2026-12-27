//! Estimate smooth changes in glyph scores across a severely blurred band.
//! The inputs are the already recalibrated scores. No more camera reads.
//!
//! With 298 tiles, |axis| ≤ 289 and |residual| ≤ 32768 the Q8 covariance
//! numerator fits in 49 magnitude bits. A slope is a weighted mean of
//! pairwise slopes between distinct integer coordinates, so its magnitude
//! is at most 256 × 65535. Products for the intercept and gain also fit
//! in exact integer arithmetic in readers using binary64.

use super::*;

const AXES: usize = 5;
const SIGNALS: usize = GLYPH_COUNT + 1;

fn axes(index: usize) -> [i64; AXES] {
    let (x, y) = optical::position(index);
    [x, y, x * y, x * x, y * y].map(i64::from)
}

/// Independent, centred one-variable regressions for one ink polarity.
/// The last signal is the gap between the top two scores. Only its linear
/// slopes are needed to estimate how contrast varies across the band.
#[derive(Default)]
struct Field {
    count: i64,
    sum: [i64; AXES],
    squares: [i64; AXES],
    total: [i64; SIGNALS],
    cross: [[i64; SIGNALS]; AXES],
}

impl Field {
    fn add(&mut self, pos: [i64; AXES], row: &Scores, light: bool) {
        let (glyph, gap) = peak(row);
        let reference = &weights::EXPECTED[usize::from(light)][glyph];
        let mut residual = [0; SIGNALS];
        for ((r, &score), &expected) in residual.iter_mut().zip(row).zip(reference) {
            *r = i64::from((score - i32::from(expected)).clamp(-32768, 32767));
        }
        residual[GLYPH_COUNT] = i64::from(gap.min(2048));

        self.count += 1;
        for (total, r) in self.total.iter_mut().zip(residual) {
            *total += r;
        }
        for (k, x) in pos.into_iter().enumerate() {
            self.sum[k] += x;
            self.squares[k] += x * x;
            for (cross, r) in self.cross[k].iter_mut().zip(residual) {
                *cross += x * r;
            }
        }
    }

    /// Replace cross-products with Q8 slopes, and score totals with Q8
    /// intercepts. Keep the raw gap sum for normalizing the local gain.
    fn fit(&mut self) {
        let n = self.count;
        if n == 0 {
            return;
        }
        for (k, axis) in self.cross.iter_mut().enumerate() {
            let variance = n * self.squares[k] - self.sum[k] * self.sum[k];
            for (slope, &total) in axis.iter_mut().zip(&self.total) {
                let cov = n * *slope - self.sum[k] * total;
                *slope = (256 * cov).checked_div(variance).unwrap_or(0);
            }
        }
        for (j, intercept) in self.total[..GLYPH_COUNT].iter_mut().enumerate() {
            let offset: i64 = self
                .sum
                .iter()
                .zip(&self.cross)
                .map(|(s, a)| s * a[j])
                .sum();
            *intercept = (256 * *intercept - offset) / n;
        }
    }

    fn apply(&self, pos: [i64; AXES], row: &mut Scores, light: bool) {
        let gradient: i64 = (0..2)
            .map(|k| (self.count * pos[k] - self.sum[k]) * self.cross[k][GLYPH_COUNT])
            .sum();
        let gain = (256 + gradient / self.total[GLYPH_COUNT].max(1)).clamp(128, 384);
        let scale = if light { (gain * 9 + 4) / 8 } else { gain };
        for (j, value) in row.iter_mut().enumerate() {
            let bias = self.total[j]
                + pos
                    .iter()
                    .zip(&self.cross)
                    .map(|(x, a)| x * a[j])
                    .sum::<i64>();
            let corrected = i64::from(*value) - ((bias + 128) >> 8).clamp(-32768, 32767);
            *value = ((corrected * scale + 128) >> 8) as i32;
        }
    }
}

pub(super) fn adjust(scores: &mut [Scores], band: u8, polarity: &impl Fn(usize) -> Option<bool>) {
    let data = kana_data_tiles(band);
    let mut fields = [Field::default(), Field::default()];
    for (i, row) in scores.iter().enumerate() {
        if let Some(light) = polarity(i) {
            fields[usize::from(light)].add(axes(data[i]), row, light);
        }
    }
    for field in &mut fields {
        field.fit();
    }
    for (i, row) in scores.iter_mut().enumerate() {
        if let Some(light) = polarity(i) {
            fields[usize::from(light)].apply(axes(data[i]), row, light);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constant_axes_and_tied_scores_have_no_slope_or_gain_change() {
        let mut rows = [[0; GLYPH_COUNT]; 3];
        // Missing tiles and the absent light polarity contribute nothing.
        adjust(&mut rows, 1, &|i| (i == 1).then_some(false));
        assert_eq!(rows[0], [0; GLYPH_COUNT]);
        assert_eq!(rows[1], weights::EXPECTED[0][0].map(i32::from));
        assert_eq!(rows[2], [0; GLYPH_COUNT]);
    }

    #[test]
    fn extreme_scores_clip_the_bias_and_scale_in_wide_arithmetic() {
        // The packed accumulator can yield signed 24-bit scores. At the
        // light gain even a uniform field needs more than 31 magnitude bits.
        let mut row = [-(1 << 23); GLYPH_COUNT];
        row[0] = (1 << 23) - 1;
        let mut rows = vec![row; KANA_DATA_TILES];
        adjust(&mut rows, 0, &|_| Some(true));
        let expected = row.map(|v| {
            let bias = if v < 0 { -32768 } else { 32767 };
            ((288 * i64::from(v - bias) + 128) >> 8) as i32
        });
        assert!(rows.iter().all(|r| *r == expected));
    }

    #[test]
    fn linear_fit_removes_bias_before_bounded_contrast_correction() {
        let mut field = Field::default();
        let mut left = [0; GLYPH_COUNT];
        let mut right = [0; GLYPH_COUNT];
        left[0] = 500;
        right[0] = 3000;
        let a = [-1, 0, 0, 1, 0];
        let b = [1, 0, 0, 1, 0];
        field.add(a, &left, true);
        field.add(b, &right, true);
        field.fit();
        assert_eq!(field.total[GLYPH_COUNT], 500 + 2048);
        field.apply(a, &mut left, true);
        field.apply(b, &mut right, true);
        let reference = weights::EXPECTED[1][0].map(i32::from);
        assert_eq!(left, reference.map(|s| (144 * s + 128) >> 8));
        assert_eq!(right, reference.map(|s| (432 * s + 128) >> 8));
    }
}
