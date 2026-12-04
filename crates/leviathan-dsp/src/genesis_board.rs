//! Optional stereo motherboard line-out models adapted from the submitted
//! Genesis patch. Nominal RC/preamp approximations, not measured circuits.
use crate::genesis_filter::{finite_input,flush,sample_rate,soft_tanh,svf_g,Svf};
use core::f32::consts::TAU;
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub enum BoardModel {#[default] Raw,Model1Va2,Model1Va6,Model2Va1}
#[derive(Clone,Debug)]
pub struct GenesisBoard {
    model:BoardModel,dc_x:[f32;2],dc_y:[f32;2],rc:[f32;2],active:[Svf;2],rate:f32,
}
impl Default for GenesisBoard {fn default()->Self{Self::new(BoardModel::Raw)}}
impl GenesisBoard {
    pub fn new(model:BoardModel)->Self{Self{model,dc_x:[0.0;2],dc_y:[0.0;2],rc:[0.0;2],active:[Svf::default();2],rate:0.0}}
    pub fn model(&self)->BoardModel{self.model}
    pub fn reset(&mut self){*self=Self::new(self.model);}
    pub fn set_model(&mut self,model:BoardModel){if self.model!=model{*self=Self::new(model);}}
    pub fn process(&mut self,frame:[f32;2],host_rate:f32)->[f32;2]{
        if self.model==BoardModel::Raw{return frame;}
        let sr=sample_rate(host_rate);if self.rate!=sr{self.reset();self.rate=sr;}
        let r=1.0-(TAU*9.0/sr).clamp(0.0001,0.05);
        let mut out=[0.0;2];
        for ch in 0..2{
            let x=finite_input(frame[ch]);let dc=flush(x-self.dc_x[ch]+r*self.dc_y[ch]);
            self.dc_x[ch]=x;self.dc_y[ch]=dc;
            out[ch]=match self.model {
                BoardModel::Raw=>x,
                BoardModel::Model1Va2|BoardModel::Model1Va6=>{
                    let va2=self.model==BoardModel::Model1Va2;
                    let g=svf_g(if va2{3390.0}else{2842.0},sr);
                    let driven=if va2{soft_tanh(1.14*dc+0.045*dc*dc)*0.96}else{dc};
                    self.rc[ch]=flush(self.rc[ch]+g/(1.0+g)*(driven-self.rc[ch]));
                    self.rc[ch]*if va2{1.12}else{1.0}
                }
                BoardModel::Model2Va1=>{
                    let x=dc-0.008*soft_tanh(28.0*dc);
                    self.active[ch].step(x,svf_g(3600.0,sr),1.0/0.68).0*1.10
                }
            };
        }
        out
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn board_preserves_stereo_and_resets_on_profile_change(){
        let mut b=GenesisBoard::default();
        assert_eq!(b.process([1.5,-0.3],48000.0),[1.5,-0.3]);
        for mode in [BoardModel::Model1Va2,BoardModel::Model1Va6,BoardModel::Model2Va1]{
            b.set_model(mode);let mut energy=0.0;
            for i in 0..2000{
                let y=b.process([if i%64<32{0.3}else{-0.3},0.0],48000.0);
                assert_eq!(y[1],0.0);assert!(y[0].is_finite());energy+=y[0].abs();
            }
            assert!(energy>1.0);
        }
        b.set_model(BoardModel::Raw);
        assert_eq!(b.process([0.1,0.9],48000.0),[0.1,0.9]);
        b.set_model(BoardModel::Model1Va2);assert_eq!(b.process([0.0;2],48000.0),[0.0;2]);
    }
}
