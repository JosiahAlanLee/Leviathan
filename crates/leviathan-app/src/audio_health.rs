// SPDX-License-Identifier: BSD-3-Clause
use std::time::Duration;

/// Fixed-size statistics for completed render bodies, transported by the
/// existing audio-to-UI ring. No device scheduling or latency is inferred.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AudioRenderHealth {
    pub sample_rate_hz: u32,
    pub frames: usize,
    pub frame_budget_ns: u64,
    pub last_render_ns: u64,
    pub peak_render_ns: u64,
    pub completed_callbacks: u64,
    pub render_budget_misses: u64,
}

impl AudioRenderHealth {
    pub(crate) fn observe(&mut self, frames: usize, sample_rate_hz: u32, elapsed: Duration) {
        if frames == 0 || sample_rate_hz == 0 {
            return;
        }
        self.sample_rate_hz = sample_rate_hz;
        self.frames = frames;
        self.frame_budget_ns = (frames as u64).saturating_mul(1_000_000_000)
            / u64::from(sample_rate_hz);
        self.last_render_ns = elapsed.as_nanos().min(u128::from(u64::MAX)) as u64;
        self.peak_render_ns = self.peak_render_ns.max(self.last_render_ns);
        self.completed_callbacks = self.completed_callbacks.saturating_add(1);
        if self.last_render_ns > self.frame_budget_ns {
            self.render_budget_misses = self.render_budget_misses.saturating_add(1);
        }
    }

    pub(crate) fn show(&self, ui: &mut eframe::egui::Ui) {
        ui.separator();
        ui.strong("Audio render timing");
        if self.completed_callbacks == 0 {
            ui.label("Waiting for a completed audio callback.");
            return;
        }
        ui.label(format!("Observed callback: {} frames at {} Hz", self.frames, self.sample_rate_hz));
        ui.label(format!("Frame budget: {:.3} ms", self.frame_budget_ns as f64 / 1_000_000.0));
        ui.label(format!("Last render: {:.3} ms", self.last_render_ns as f64 / 1_000_000.0));
        ui.label(format!("Peak render: {:.3} ms", self.peak_render_ns as f64 / 1_000_000.0));
        ui.label(format!("Render-budget misses: {} / {} callbacks",
            self.render_budget_misses, self.completed_callbacks));
        ui.small("Peak and miss counts cover this stream. Elapsed render time includes any preemption; this is not device latency or an OS xrun counter.");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui;

    #[test]
    fn render_health_uses_each_observed_block_budget_and_keeps_the_peak() {
        let mut health = AudioRenderHealth::default();
        health.observe(256, 48_000, Duration::from_millis(8));
        assert_eq!(health.frame_budget_ns, 5_333_333);
        assert_eq!((health.completed_callbacks, health.render_budget_misses), (1, 1));
        health.observe(256, 48_000, Duration::from_millis(2));
        assert_eq!(health.peak_render_ns, 8_000_000);
        assert_eq!(health.last_render_ns, 2_000_000);
        assert_eq!((health.completed_callbacks, health.render_budget_misses), (2, 1));
        health.observe(64, 96_000, Duration::from_micros(700));
        assert_eq!((health.frames, health.sample_rate_hz), (64, 96_000));
        assert_eq!(health.frame_budget_ns, 666_666);
        assert_eq!((health.completed_callbacks, health.render_budget_misses), (3, 2));
        assert_eq!(health.peak_render_ns, 8_000_000);
        let previous = health;
        health.observe(0, 48_000, Duration::from_millis(20));
        health.observe(256, 0, Duration::from_millis(20));
        assert_eq!(health, previous, "an empty block has no audio frame budget");
    }

    #[test]
    fn render_health_panel_names_render_misses_and_displays_observed_units() {
        let ctx = egui::Context::default();
        let mut health = AudioRenderHealth::default();
        health.observe(256, 48_000, Duration::from_millis(6));
        let output = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| health.show(ui));
        });
        for label in ["Observed callback: 256 frames at 48000 Hz", "Frame budget: 5.333 ms",
            "Last render: 6.000 ms", "Peak render: 6.000 ms", "Render-budget misses: 1 / 1 callbacks"]
        {
            assert!(output.shapes.iter().any(|shape| matches!(&shape.shape,
                egui::Shape::Text(text) if text.galley.text() == label)), "missing {label}");
        }
    }
}
