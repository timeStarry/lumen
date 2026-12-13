//! Camera samples to white-balanced, scene-linear sRGB. This transform is
//! shared by full resolution development and the small metering grid.

use crate::icc::{rgb_to_xyz_d65, KnownGamut};
use rawloader::RawImage;

pub(super) struct Calibration {
    matrix: [[f32; 4]; 3],
    black: [f32; 4],
    scale: [f32; 4],
}

impl Calibration {
    pub(super) fn new(raw: &RawImage) -> Self {
        let valid = |wb: [f32; 4]| wb[..3].iter().all(|v| v.is_finite() && *v > 0.0);
        let mut wb = raw.wb_coeffs;
        if !valid(wb) {
            wb = raw.neutralwb();
        }
        if !valid(wb) {
            wb = [1.0; 4];
        }
        let black = raw.blacklevels.map(f32::from);
        let scale = std::array::from_fn(|c| {
            let range = (f32::from(raw.whitelevels[c]) - black[c]).max(1.0);
            let multiplier = wb[c] / wb[1];
            if multiplier.is_finite() && multiplier > 0.0 {
                multiplier / range
            } else {
                1.0 / range
            }
        });
        Self {
            black,
            scale,
            matrix: camera_to_srgb(raw.xyz_to_cam),
        }
    }

    #[inline]
    pub(super) fn sample(&self, value: f32, c: usize) -> f32 {
        (value - self.black[c]).max(0.0) * self.scale[c]
    }

    #[inline]
    pub(super) fn rgb(&self, camera: [f32; 4]) -> [f32; 3] {
        self.matrix.map(|row| {
            row[0] * camera[0] + row[1] * camera[1] + row[2] * camera[2] + row[3] * camera[3]
        })
    }
}

fn camera_to_srgb(xyz_to_camera: [[f32; 3]; 4]) -> [[f32; 4]; 3] {
    // Row normalization must be applied in RGB space: equal RGB denotes D65,
    // whereas equal XYZ denotes illuminant E. Normalizing XYZ first shifts
    // even a perfectly balanced grey towards red.
    let srgb_to_xyz = rgb_to_xyz_d65(KnownGamut::Srgb);
    let rgb_to_camera = xyz_to_camera.map(|row| {
        std::array::from_fn(|c| {
            row[0] * srgb_to_xyz[0][c] + row[1] * srgb_to_xyz[1][c] + row[2] * srgb_to_xyz[2][c]
        })
    });
    let matrix = RawImage::normalized_pseudoinverse(rgb_to_camera);
    if matrix.iter().all(|row| {
        row.iter().all(|c| c.is_finite()) && (row.iter().sum::<f32>() - 1.0).abs() < 0.001
    }) {
        matrix
    } else {
        // Keep the uncalibrated RGB fallback for missing or singular profiles.
        [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daylight_matrix_preserves_neutrals_for_three_and_four_camera_planes() {
        for extra in [[0.0; 3], [0.05, 0.82, 0.19]] {
            let matrix = camera_to_srgb([
                [1.0339, -0.3822, -0.089],
                [-0.4183, 1.2023, 0.2436],
                [-0.0671, 0.1638, 0.7049],
                extra,
            ]);
            for row in matrix {
                assert!((row.iter().sum::<f32>() - 1.0).abs() < 0.00001);
            }
            assert!(matrix[0][0] > 1.4 && matrix[1][2] < -0.1);
        }
    }

    #[test]
    fn invalid_camera_profile_does_not_tint_or_zero_the_frame() {
        for bad in [0.0, f32::NAN, f32::INFINITY] {
            let matrix = camera_to_srgb([[bad; 3]; 4]);
            for (i, row) in matrix.iter().enumerate() {
                assert_eq!(row[i], 1.0);
                assert_eq!(row.iter().sum::<f32>(), 1.0);
            }
        }
    }
}
