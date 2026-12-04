//! Optional composition of independent output processors. No synth or
//! rack is owned or mutated. Bypass is the default.
use crate::{genesis_dac::{PcmDac,PcmMode},genesis_board::{GenesisBoard,BoardModel},crt_speaker::{CrtSpeaker,CrtModel}};
#[derive(Clone,Copy,Debug,Default,PartialEq)]
pub struct OutputProfile{pub dac:PcmMode,pub board:BoardModel,pub speaker:CrtModel}
impl OutputProfile{
    /// For an already converted OPN2 chip stream, not a second DAC stage.
    pub const fn bedroom_1996()->Self{Self{dac:PcmMode::Bypass,board:BoardModel::Model1Va2,speaker:CrtModel::Bedroom13Inch}}
    pub const fn stereo_1996()->Self{Self{dac:PcmMode::Bypass,board:BoardModel::Model1Va2,speaker:CrtModel::Trinitron20Inch}}
}
#[derive(Clone,Debug,Default)]
pub struct GenesisOutput{pub dac:PcmDac,pub board:GenesisBoard,pub speaker:CrtSpeaker}
impl GenesisOutput{
    pub fn new(profile:OutputProfile)->Self{Self{dac:PcmDac::new(profile.dac),board:GenesisBoard::new(profile.board),speaker:CrtSpeaker::new(profile.speaker)}}
    pub fn set_profile(&mut self,p:OutputProfile){self.dac.set_mode(p.dac);self.board.set_model(p.board);self.speaker.set_model(p.speaker);}
    pub fn reset(&mut self){self.dac.reset();self.board.reset();self.speaker.reset();}
    pub fn process(&mut self,input:[f32;2],sr:f32)->[f32;2]{
        let x=self.dac.process(input,sr);let x=self.board.process(x,sr);self.speaker.process(x,sr)
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn composition_is_optional_and_matches_discrete_stages(){
        let mut c=GenesisOutput::default();
        assert_eq!(c.process([1.8,-0.5],48000.0),[1.8,-0.5]);
        for profile in [
            OutputProfile::bedroom_1996(),OutputProfile::stereo_1996(),
            OutputProfile{dac:PcmMode::Ladder9,..Default::default()},
            OutputProfile{board:BoardModel::Model2Va1,..Default::default()},
            OutputProfile{speaker:CrtModel::Bedroom13Inch,..Default::default()},
        ]{
            c=GenesisOutput::new(profile);
            let mut d=PcmDac::new(profile.dac);let mut b=GenesisBoard::new(profile.board);let mut t=CrtSpeaker::new(profile.speaker);
            for i in 0..512{
                let x=[(i%63) as f32/64.0-0.5,(i%29) as f32/32.0-0.5];
                let expected=t.process(b.process(d.process(x,48000.0),48000.0),48000.0);
                assert_eq!(c.process(x,48000.0),expected);
            }
        }
    }
}
