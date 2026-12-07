//! A recording is a candidate until the user explicitly keeps it.
//! All PCM preparation and final ownership remain on the UI thread.
use std::sync::Arc;

use eframe::egui;
use leviathan_dsp::CaptureTap;

use crate::audition::{Request, Sample};
use crate::capture::Take;
use crate::kit::KitSample;
use crate::project::InstrumentSettings;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Stereo,
    Kit(usize),
}

impl Target {
    fn generation(self, instruments: &InstrumentSettings) -> Option<u64> {
        match self {
            Self::Stereo => instruments.take.as_ref().map(|take| take.generation()),
            Self::Kit(slot) => instruments.kit.samples.get(slot)
                .and_then(Option::as_ref).map(|sample| sample.generation()),
        }
    }
}

struct Destination {
    project: u64,
    target: Target,
    generation: Option<u64>,
    source: CaptureTap,
}

struct Pending {
    destination: Destination,
    sample: Sample,
}

pub enum Action {
    Audition(Request),
    Stop,
    Keep,
    Discard,
}

#[derive(Default)]
pub struct CaptureReview {
    armed: Option<Destination>,
    pending: Option<Pending>,
    status: String,
}

impl CaptureReview {
    pub fn has_pending(&self) -> bool { self.pending.is_some() }

    pub fn reset(&mut self) { *self = Self::default(); }

    pub fn arm(
        &mut self, project: u64, source: CaptureTap, kit_slot: Option<usize>,
        instruments: &InstrumentSettings,
    ) {
        let target = kit_slot.map_or(Target::Stereo, Target::Kit);
        self.armed = Some(Destination {
            project, target, generation: target.generation(instruments), source,
        });
        self.status.clear();
    }

    pub fn cancel(&mut self) { self.armed = None; }

    pub fn finish(&mut self, project: u64, take: Arc<Take>) -> Result<(), String> {
        let destination = self.armed.take().ok_or("Capture destination is no longer available")?;
        if destination.project != project {
            return Err("Capture belongs to a different project".into());
        }
        let sample = match destination.target {
            Target::Stereo => Sample::Take(take),
            Target::Kit(slot) => Sample::Kit(KitSample::from_capture(slot, &take)?),
        };
        self.pending = Some(Pending { destination, sample });
        self.status.clear();
        Ok(())
    }

    fn audition(&self) -> Option<Request> {
        let sample = self.pending.as_ref()?.sample.clone();
        let len = match &sample {
            Sample::Take(take) => take.frames.len(),
            Sample::Kit(sample) => sample.pcm.len(),
            Sample::Stereo(sample) => sample.frames.len(),
        };
        Some(Request { sample, range: 0..len, reverse: false })
    }

    pub fn keep(&mut self, project: u64, instruments: &mut InstrumentSettings) -> Option<Target> {
        let pending = self.pending.as_ref()?;
        let destination = &pending.destination;
        if destination.project != project {
            self.status = "Project changed. Discard this recording and capture again.".into();
            return None;
        }
        if destination.target.generation(instruments) != destination.generation {
            self.status = "Destination changed after recording was armed. The newer sample is retained; discard this recording and capture again.".into();
            return None;
        }
        match (&pending.sample, destination.target) {
            (Sample::Take(take), Target::Stereo) => instruments.take = Some(take.clone()),
            (Sample::Kit(sample), Target::Kit(slot)) => {
                if let Err(error) = instruments.kit.replace(slot, sample.clone()) {
                    self.status = error;
                    return None;
                }
            }
            _ => return None,
        }
        let target = destination.target;
        self.pending = None;
        self.status.clear();
        Some(target)
    }

    pub fn discard(&mut self) {
        self.pending = None;
        self.status.clear();
    }

    pub fn draw(&self, ui: &mut egui::Ui, has_audio: bool) -> Option<Action> {
        let pending = self.pending.as_ref()?;
        let (rate, frames) = match &pending.sample {
            Sample::Take(take) => (take.rate, take.frames.len()),
            Sample::Kit(sample) => (sample.rate, sample.pcm.len()),
            Sample::Stereo(sample) => (sample.rate, sample.frames.len()),
        };
        let mut action = None;
        ui.group(|ui| {
            ui.strong(format!("Review capture · {}", crate::rack_ui::tap_name(pending.destination.source)));
            let target = match pending.destination.target {
                Target::Stereo => "Stereo take · left/right retained".into(),
                Target::Kit(slot) => format!("Kit {} · mono (L + R) / 2", slot + 1),
            };
            ui.label(format!("{:.2} s · {rate} Hz · {target}", frames as f64 / f64::from(rate)));
            ui.small("Audition previews this candidate. Keep replaces the target sample. Review or discard before arming another capture; an unkept recording is not saved with the project.");
            ui.horizontal_wrapped(|ui| {
                if ui.add_enabled(has_audio, egui::Button::new("Audition capture")).clicked() {
                    action = self.audition().map(Action::Audition);
                }
                if ui.add_enabled(has_audio, egui::Button::new("Stop audition")).clicked() { action = Some(Action::Stop); }
                if ui.button("Keep capture").clicked() { action = Some(Action::Keep); }
                if ui.button("Discard capture").clicked() { action = Some(Action::Discard); }
            });
            if !self.status.is_empty() { ui.colored_label(egui::Color32::LIGHT_RED, &self.status); }
        });
        action
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn take(pair: [i16; 2]) -> Arc<Take> { Take::new(48_000, vec![pair; 16]).unwrap() }

    #[test]
    fn stereo_candidate_is_non_destructive_and_audition_uses_the_kept_pcm() {
        let mut instruments = InstrumentSettings::default();
        let original = take([100, -200]);
        instruments.take = Some(original.clone());
        let candidate = take([3000, -7000]);
        let mut review = CaptureReview::default();
        review.arm(5, CaptureTap::Master, None, &instruments);
        review.finish(5, candidate.clone()).unwrap();
        assert!(Arc::ptr_eq(instruments.take.as_ref().unwrap(), &original));
        let Sample::Take(audition) = review.audition().unwrap().sample else { panic!("stereo audition") };
        assert!(Arc::ptr_eq(&candidate, &audition));
        assert_eq!(review.keep(5, &mut instruments), Some(Target::Stereo));
        assert!(Arc::ptr_eq(instruments.take.as_ref().unwrap(), &candidate));
        assert_eq!(instruments.take.as_ref().unwrap().frames[0], [3000, -7000]);
        assert!(!review.has_pending());
    }

    #[test]
    fn kit_audition_and_commit_use_the_same_explicit_mono_conversion() {
        let mut instruments = InstrumentSettings::default();
        let mut review = CaptureReview::default();
        review.arm(5, CaptureTap::PatchAux, Some(2), &instruments);
        review.finish(5, take([32767, -32768])).unwrap();
        let Sample::Kit(audition) = review.audition().unwrap().sample else { panic!("mono audition") };
        assert!(audition.pcm.iter().all(|&frame| frame == 0));
        assert!(instruments.kit.samples[2].is_none());
        assert_eq!(review.keep(5, &mut instruments), Some(Target::Kit(2)));
        assert!(Arc::ptr_eq(instruments.kit.samples[2].as_ref().unwrap(), &audition));
        assert!(instruments.take.is_none());
    }

    #[test]
    fn changed_destination_or_project_cannot_be_overwritten_by_a_stale_capture() {
        for kit_slot in [None, Some(1)] {
            let mut instruments = InstrumentSettings::default();
            let mut review = CaptureReview::default();
            review.arm(5, CaptureTap::Master, kit_slot, &instruments);
            review.finish(5, take([100, 200])).unwrap();
            assert!(review.keep(6, &mut instruments).is_none());
            match kit_slot {
                None => instruments.take = Some(take([400, 800])),
                Some(slot) => instruments.kit.capture_into(slot, &take([400, 800])).unwrap(),
            }
            let generation = kit_slot.map_or(Target::Stereo, Target::Kit).generation(&instruments);
            assert!(review.keep(5, &mut instruments).is_none());
            assert_eq!(kit_slot.map_or(Target::Stereo, Target::Kit).generation(&instruments), generation);
            assert!(review.has_pending());
            review.discard();
            assert!(!review.has_pending());
        }
    }

    #[test]
    fn reset_or_cancel_forgets_the_armed_destination() {
        let instruments = InstrumentSettings::default();
        let mut review = CaptureReview::default();
        review.arm(5, CaptureTap::Master, None, &instruments);
        review.cancel();
        assert!(review.finish(5, take([100, 200])).is_err());
        review.arm(5, CaptureTap::Master, None, &instruments);
        review.reset();
        assert!(review.finish(5, take([100, 200])).is_err());
    }
}
