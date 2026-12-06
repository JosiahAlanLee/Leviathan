//! Persistent lane settings for the optional Jungle bank sampler adapter.
use eframe::egui;
use leviathan_core::NUM_LANES;
use leviathan_dsp::{SynthRack,jungle_sampler::JungleLane,jungle_stretch::{GrainAlgorithm,StretchParams,GateRelease},
    jungle_converter::{ClockTracking,ConverterModel},jungle_filter::FilterModel};
use serde::{Deserialize,Serialize};

#[derive(Clone,Copy,Debug,Default,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
enum Source{#[default]Classic,Cyclic,Quadrature}
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
enum Converter{#[default]Bypass,Linear16,S950}
#[derive(Clone,Copy,Debug,PartialEq,Serialize,Deserialize)]
#[serde(default)]
pub struct LaneSettings{
    source:Source,anchor_rate:f32,pitch_ratio:f32,cycle_ms:f32,overlap:f32,
    one_shot:bool,release_seconds:f32,converter:Converter,clock_hz:f32,
    clock_tracking:bool,carry_error:bool,filter:bool,cutoff_hz:f32,filter_tracking:bool,
}
impl Default for LaneSettings{
    fn default()->Self{Self{source:Source::Classic,anchor_rate:0.30,pitch_ratio:1.0,cycle_ms:10.5,overlap:0.22,
        one_shot:false,release_seconds:0.03,converter:Converter::Bypass,clock_hz:26000.0,
        clock_tracking:true,carry_error:true,filter:false,cutoff_hz:9000.0,filter_tracking:true}}
}
impl LaneSettings{
    fn runtime(self)->JungleLane{
        let tracking=|enabled|if enabled{ClockTracking::Downward}else{ClockTracking::Fixed};
        JungleLane{
            grain:match self.source{
                Source::Classic=>None,
                Source::Cyclic|Source::Quadrature=>Some(StretchParams{
                    algorithm:if self.source==Source::Cyclic{GrainAlgorithm::Cyclic}else{GrainAlgorithm::Quadrature},
                    anchor_rate:self.anchor_rate,pitch_ratio:self.pitch_ratio,cycle_ms:self.cycle_ms,overlap:self.overlap,
                }),
            },
            release:if self.source==Source::Classic||self.one_shot{GateRelease::OneShot}else{GateRelease::Seconds(self.release_seconds)},
            converter:match self.converter{
                Converter::Bypass=>ConverterModel::Bypass,Converter::Linear16=>ConverterModel::Linear16,
                Converter::S950=>ConverterModel::S950{clock_hz:self.clock_hz,tracking:tracking(self.clock_tracking),carry_error:self.carry_error},
            },
            filter:if self.filter{FilterModel::Butterworth6{cutoff_hz:self.cutoff_hz,tracking:tracking(self.filter_tracking)}}else{FilterModel::Bypass},
        }
    }
    fn valid(self)->bool{
        let ok=|x:f32,a:f32,b:f32|x.is_finite()&&(a..=b).contains(&x);
        ok(self.anchor_rate,0.0,2.0)&&ok(self.pitch_ratio,0.125,8.0)&&ok(self.cycle_ms,2.5,60.0)
            &&ok(self.overlap,0.05,0.5)&&ok(self.release_seconds,0.0,10.0)
            &&ok(self.clock_hz,1000.0,100000.0)&&ok(self.cutoff_hz,40.0,20000.0)&&self.runtime().is_valid()
    }
}
#[derive(Clone,Copy,Debug,PartialEq,Serialize,Deserialize)]
#[serde(default)]
pub struct JungleSettings {
    version: u8,
    #[serde(deserialize_with = "leviathan_core::lane_serde::deserialize")]
    lanes: [LaneSettings; NUM_LANES],
}
impl Default for JungleSettings{fn default()->Self{Self{version:1,lanes:[LaneSettings::default();NUM_LANES]}}}
impl JungleSettings{
    pub fn is_default(&self)->bool{*self==Self::default()}
    pub fn is_valid(&self)->bool{self.version==1&&self.lanes.iter().all(|l|l.valid())}
    pub fn active(&self,lane:usize)->bool{self.lanes.get(lane).is_some_and(|l|l.runtime().active())}
    pub fn grain(&self,lane:usize)->bool{self.lanes.get(lane).is_some_and(|l|l.source!=Source::Classic)}
    pub fn lane(&self,lane:usize)->Option<JungleLane>{self.lanes.get(lane).map(|l|l.runtime())}
    pub fn apply(self,rack:&mut SynthRack){for (i,l) in self.lanes.into_iter().enumerate(){rack.set_jungle_lane(i,l.runtime());}}
    #[cfg(test)]
    pub fn test_cyclic(&mut self,lane:usize){self.lanes[lane]=LaneSettings{source:Source::Cyclic,converter:Converter::Linear16,..Default::default()};}
}
#[derive(Default)]
pub struct JungleUi{open:bool,lane:usize,draft:LaneSettings}
impl JungleUi{
    pub fn reset(&mut self){*self=Self::default();}
    pub fn button(&mut self,ui:&mut egui::Ui,lane:usize,settings:&JungleSettings){
        if ui.button("Sampler grain & converter…").clicked(){
            if !self.open||self.lane!=lane{self.lane=lane;self.draft=settings.lanes[lane];}
            self.open=true;
        }
    }
    pub fn draw(&mut self,ctx:&egui::Context,settings:&mut JungleSettings)->bool{
        if !self.open{return false;}
        let mut open=self.open;let mut changed=false;let lane=self.lane;let d=&mut self.draft;
        egui::Window::new(format!("Jungle sampler · Lane {}",lane+1)).id(egui::Id::new("jungle-sampler"))
            .open(&mut open).default_width(480.0).show(ctx,|ui|{
            ui.small("Bank sampler input only. Capture and routed audio retain their existing paths.");
            ui.horizontal_wrapped(|ui|{
                if ui.button("Classic reset").clicked(){*d=LaneSettings::default();}
                if ui.button("S1000 cyclic").clicked(){*d=LaneSettings{source:Source::Cyclic,converter:Converter::Linear16,..Default::default()};}
                if ui.button("S950 colored cyclic").clicked(){*d=LaneSettings{source:Source::Cyclic,converter:Converter::S950,filter:true,..Default::default()};}
                if ui.button("Revert").clicked(){*d=settings.lanes[lane];}
                if ui.add_enabled(*d!=settings.lanes[lane]&&d.valid(),egui::Button::new("Apply")).clicked(){settings.lanes[lane]=*d;changed=true;}
            });
            egui::ScrollArea::vertical().max_height((ctx.screen_rect().height()*0.65).max(120.0)).show(ui,|ui|{
                ui.heading("Playback source");
                ui.horizontal_wrapped(|ui|{
                    ui.selectable_value(&mut d.source,Source::Classic,"Classic");
                    ui.selectable_value(&mut d.source,Source::Cyclic,"Cyclic");
                    ui.selectable_value(&mut d.source,Source::Quadrature,"Quadrature");
                });
                ui.add_enabled_ui(d.source!=Source::Classic,|ui|{
                    ui.add(egui::Slider::new(&mut d.anchor_rate,0.0..=2.0).text("Source speed (0 = freeze)"));
                    ui.add(egui::Slider::new(&mut d.pitch_ratio,0.125..=8.0).logarithmic(true).text("Pitch multiplier"));
                    ui.add(egui::Slider::new(&mut d.cycle_ms,2.5..=60.0).text("Cycle ms"));
                    ui.add_enabled_ui(d.source==Source::Cyclic,|ui|{ui.add(egui::Slider::new(&mut d.overlap,0.05..=0.5).text("Overlap"));});
                    ui.checkbox(&mut d.one_shot,"One shot (ignore key-off)");
                    ui.add_enabled_ui(!d.one_shot,|ui|{ui.add(egui::Slider::new(&mut d.release_seconds,0.0..=10.0).text("Release s"));});
                    ui.small("Pitch follows note CV. Legacy timbre/loop macros are not stretch parameters; bank and window selection remain active.");
                });
                ui.heading("Converter");
                ui.horizontal_wrapped(|ui|{
                    ui.selectable_value(&mut d.converter,Converter::Bypass,"Bypass");
                    ui.selectable_value(&mut d.converter,Converter::Linear16,"Linear 16");
                    ui.selectable_value(&mut d.converter,Converter::S950,"S950-style 12 bit");
                });
                ui.add_enabled_ui(d.converter==Converter::S950,|ui|{
                    ui.add(egui::Slider::new(&mut d.clock_hz,1000.0..=100000.0).logarithmic(true).text("Clock Hz"));
                    ui.checkbox(&mut d.clock_tracking,"Track clock downward");
                    ui.checkbox(&mut d.carry_error,"Carry-error coloration");
                });
                ui.heading("Output filter");
                ui.checkbox(&mut d.filter,"Six-pole Butterworth");
                ui.add_enabled_ui(d.filter,|ui|{
                    ui.add(egui::Slider::new(&mut d.cutoff_hz,40.0..=20000.0).logarithmic(true).text("Cutoff Hz"));
                    ui.checkbox(&mut d.filter_tracking,"Track cutoff downward");
                });
                ui.small("Converter and filter are optional even with classic playback. Classic retains its original filter and gain; grain bypasses them. Apply restarts a held sampler note.");
            });
        });
        self.open=open;changed
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn persisted_settings_are_validated_and_legacy_defaults_stay_bypassed(){
        let mut s=JungleSettings::default();assert!(s.is_default());assert!(!s.active(0));
        s.test_cyclic(1);assert!(s.active(1)&&s.grain(1)&&s.is_valid());
        let restored:JungleSettings=serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(s,restored);
        s.lanes[1].cycle_ms=0.0;assert!(!s.is_valid());
    }
}
