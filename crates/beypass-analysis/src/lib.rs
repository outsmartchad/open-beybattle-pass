//! Offline launch kinematics, session statistics, and terminal ASCII curve rendering
//! for Takara Tomy Beybattle Pass telemetry.

use beypass_protocol::LaunchProfile;
use serde::{Deserialize, Serialize};

/// Kinematic metrics derived from one [`LaunchProfile`] (`0x70..=0x73`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProfileMetrics {
    pub sample_count: usize,
    pub initial_rpm: u16,
    pub peak_rpm: u16,
    pub final_rpm: u16,
    pub mean_rpm: f64,
    pub time_to_peak_ms: f64,
    pub total_duration_ms: f64,
    /// Peak positive rotational acceleration (`RPM / ms`) across adjacent rotation periods.
    pub peak_acceleration_rpm_per_ms: f64,
    /// Average post-peak spin-down rate (`RPM / ms`, positive magnitude).
    pub decay_rate_rpm_per_ms: f64,
    /// Mean-to-peak smoothness ratio (`0.0..=1.0`).
    pub stability_ratio: f64,
}

/// Aggregate session statistics computed over a slice of Shoot Power readings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionSummary {
    pub count: usize,
    pub min_sp: u16,
    pub max_sp: u16,
    pub mean_sp: f64,
    pub median_sp: f64,
    pub p90_sp: u16,
    pub std_dev_sp: f64,
    /// Consistency index (`100 * (1 - cv)` clamped to `0..=100`).
    pub consistency_pct: f64,
}

/// Analyze a decoded velocity curve into kinematic launch metrics.
pub fn analyze_profile(profile: &LaunchProfile) -> Option<ProfileMetrics> {
    if profile.points.is_empty() {
        return None;
    }

    let mut peak_idx = 0usize;
    let mut peak_rpm = 0u16;
    let mut sum_rpm = 0.0_f64;

    for (idx, pt) in profile.points.iter().enumerate() {
        sum_rpm += f64::from(pt.rpm);
        if pt.rpm > peak_rpm {
            peak_rpm = pt.rpm;
            peak_idx = idx;
        }
    }

    let mean_rpm = sum_rpm / (profile.points.len() as f64);
    let time_to_peak_ms = profile.points[peak_idx].elapsed_ms;
    let total_duration_ms = profile.total_duration_ms();

    let mut peak_accel = 0.0_f64;
    for win in profile.points.windows(2) {
        let dt = (win[1].elapsed_ms - win[0].elapsed_ms).max(0.001);
        let d_rpm = f64::from(win[1].rpm) - f64::from(win[0].rpm);
        let slope = d_rpm / dt;
        if slope > peak_accel {
            peak_accel = slope;
        }
    }

    let post_peak_dt = (total_duration_ms - time_to_peak_ms).max(0.0);
    let decay_rate = if post_peak_dt > 0.0 {
        (f64::from(peak_rpm) - f64::from(profile.final_rpm())).max(0.0) / post_peak_dt
    } else {
        0.0
    };

    let stability_ratio = if peak_rpm > 0 {
        (mean_rpm / f64::from(peak_rpm)).clamp(0.0, 1.0)
    } else {
        0.0
    };

    Some(ProfileMetrics {
        sample_count: profile.points.len(),
        initial_rpm: profile.initial_rpm(),
        peak_rpm,
        final_rpm: profile.final_rpm(),
        mean_rpm,
        time_to_peak_ms,
        total_duration_ms,
        peak_acceleration_rpm_per_ms: peak_accel,
        decay_rate_rpm_per_ms: decay_rate,
        stability_ratio,
    })
}

/// Compute aggregate Shoot Power consistency statistics over a set of launches.
pub fn summarize_session(sps: &[u16]) -> Option<SessionSummary> {
    if sps.is_empty() {
        return None;
    }
    let mut sorted = sps.to_vec();
    sorted.sort_unstable();

    let n = sorted.len();
    let min_sp = sorted[0];
    let max_sp = sorted[n - 1];
    let mean_sp = sorted.iter().map(|&v| f64::from(v)).sum::<f64>() / (n as f64);
    let median_sp = if n % 2 == 1 {
        f64::from(sorted[n / 2])
    } else {
        (f64::from(sorted[n / 2 - 1]) + f64::from(sorted[n / 2])) / 2.0
    };
    let p90_idx = ((n as f64) * 0.9).ceil().clamp(1.0, n as f64) as usize - 1;
    let p90_sp = sorted[p90_idx];

    let variance = sorted
        .iter()
        .map(|&v| {
            let d = f64::from(v) - mean_sp;
            d * d
        })
        .sum::<f64>()
        / (n as f64);
    let std_dev_sp = variance.sqrt();
    let consistency_pct = if mean_sp > 0.0 {
        ((1.0 - (std_dev_sp / mean_sp)) * 100.0).clamp(0.0, 100.0)
    } else {
        0.0
    };

    Some(SessionSummary {
        count: n,
        min_sp,
        max_sp,
        mean_sp,
        median_sp,
        p90_sp,
        std_dev_sp,
        consistency_pct,
    })
}

/// Render a clean Unicode terminal plot of a launch's RPM vs. non-uniform elapsed milliseconds.
pub fn render_ascii_curve(profile: &LaunchProfile, width: usize, height: usize) -> String {
    if profile.points.is_empty() || width < 10 || height < 4 {
        return String::new();
    }

    let max_rpm = profile.peak_rpm().max(1);
    let min_rpm = profile.points.iter().map(|p| p.rpm).min().unwrap_or(0);
    let y_max = ((max_rpm as f64 / 1000.0).ceil() * 1000.0).max(1000.0);
    let y_min = ((min_rpm as f64 / 1000.0).floor() * 1000.0).max(0.0);
    let y_span = (y_max - y_min).max(1000.0);

    let t_min = profile.points.first().map(|p| p.elapsed_ms).unwrap_or(0.0);
    let t_max = profile.total_duration_ms().max(t_min + 1.0);
    let t_span = t_max - t_min;

    let mut grid = vec![vec![' '; width]; height];

    // Map each rotation sample onto the non-uniform elapsed_ms grid
    let mut coords = Vec::with_capacity(profile.points.len());
    let mut peak_coord = (0usize, 0usize);
    let mut best_rpm = 0u16;

    for pt in &profile.points {
        let nx = ((pt.elapsed_ms - t_min) / t_span).clamp(0.0, 1.0);
        let ny = ((f64::from(pt.rpm) - y_min) / y_span).clamp(0.0, 1.0);
        let col = (nx * ((width - 1) as f64)).round() as usize;
        let row = (height - 1) - (ny * ((height - 1) as f64)).round() as usize;
        coords.push((col, row));
        if pt.rpm >= best_rpm {
            best_rpm = pt.rpm;
            peak_coord = (col, row);
        }
    }

    // Interpolate connecting segments between samples
    for win in coords.windows(2) {
        let (x0, y0) = (win[0].0 as isize, win[0].1 as isize);
        let (x1, y1) = (win[1].0 as isize, win[1].1 as isize);
        let steps = (x1 - x0).abs().max((y1 - y0).abs()).max(1);
        for s in 0..=steps {
            let x = (x0 + (x1 - x0) * s / steps) as usize;
            let y = (y0 + (y1 - y0) * s / steps) as usize;
            if grid[y][x] == ' ' {
                grid[y][x] = '·';
            }
        }
    }

    for &(col, row) in &coords {
        grid[row][col] = '●';
    }
    grid[peak_coord.1][peak_coord.0] = '★';

    let mut out = String::new();
    for (r, row_chars) in grid.iter().enumerate() {
        let label = if r == 0 {
            format!("{:>6} │", y_max as u32)
        } else if r == height - 1 {
            format!("{:>6} │", y_min as u32)
        } else if r == height / 2 {
            format!("{:>6} │", ((y_max + y_min) / 2.0) as u32)
        } else {
            "       │".to_string()
        };
        out.push_str(&label);
        for &ch in row_chars {
            out.push(ch);
        }
        out.push('\n');
    }

    out.push_str("       └");
    for _ in 0..width {
        out.push('─');
    }
    out.push('\n');

    let left_t = format!("{:.0}ms", t_min);
    let right_t = format!("{:.0}ms (peak ★ {} RPM)", t_max, max_rpm);
    let pad = width.saturating_sub(left_t.len() + right_t.len());
    out.push_str(&format!(
        "        {}{}{}\n",
        left_t,
        " ".repeat(pad.max(1)),
        right_t
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use beypass_protocol::ProfilePoint;

    #[test]
    fn kinematics_and_ascii_plot() {
        let profile = LaunchProfile {
            points: vec![
                ProfilePoint {
                    ticks: 1250,
                    rpm: 6000,
                    elapsed_ms: 10.0,
                },
                ProfilePoint {
                    ticks: 750,
                    rpm: 10000,
                    elapsed_ms: 16.0,
                },
                ProfilePoint {
                    ticks: 625,
                    rpm: 12000,
                    elapsed_ms: 21.0,
                },
                ProfilePoint {
                    ticks: 800,
                    rpm: 9375,
                    elapsed_ms: 27.4,
                },
                ProfilePoint {
                    ticks: 1000,
                    rpm: 7500,
                    elapsed_ms: 35.4,
                },
                ProfilePoint {
                    ticks: 1500,
                    rpm: 5000,
                    elapsed_ms: 47.4,
                },
            ],
        };

        let m = analyze_profile(&profile).expect("metrics");
        assert_eq!(m.peak_rpm, 12000);
        assert!((m.time_to_peak_ms - 21.0).abs() < 1e-6);
        assert!(m.peak_acceleration_rpm_per_ms > 600.0);
        assert!(m.decay_rate_rpm_per_ms > 200.0);
        assert!(m.stability_ratio > 0.65 && m.stability_ratio < 0.75);

        let plot = render_ascii_curve(&profile, 44, 8);
        assert!(plot.contains('★'));
        assert!(plot.contains("12000 RPM"));
    }

    #[test]
    fn session_summary_stats() {
        let s = summarize_session(&[9000, 10000, 11000, 10500, 9500]).unwrap();
        assert_eq!(s.count, 5);
        assert_eq!(s.min_sp, 9000);
        assert_eq!(s.max_sp, 11000);
        assert!((s.mean_sp - 10000.0).abs() < 1e-6);
        assert!((s.median_sp - 10000.0).abs() < 1e-6);
        assert!(s.consistency_pct > 90.0);
    }
}
