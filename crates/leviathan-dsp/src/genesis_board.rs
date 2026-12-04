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
    #[test]fn default_is_raw_and_passes_through_unchanged(){
        let mut b=GenesisBoard::default();
        assert_eq!(b.model(),BoardModel::Raw);
        assert_eq!(b.process([0.5,-0.7],48000.0),[0.5,-0.7]);
        // Raw bypasses the filter even at odd rates and with NaN host rate.
        assert_eq!(b.process([1.0,2.0],0.0),[1.0,2.0]);
        assert_eq!(b.process([1.0,2.0],f32::NAN),[1.0,2.0]);
    }
    #[test]fn non_finite_input_is_sanitized_to_finite_output(){
        for model in [BoardModel::Model1Va2,BoardModel::Model1Va6,BoardModel::Model2Va1]{
            let mut b=GenesisBoard::new(model);
            let y=b.process([f32::NAN,f32::INFINITY],48000.0);
            assert!(y.iter().all(|v|v.is_finite()));
            let y=b.process([f32::NEG_INFINITY,f32::NAN],48000.0);
            assert!(y.iter().all(|v|v.is_finite()));
        }
    }
    #[test]fn out_of_range_input_is_clamped_to_plus_minus_8(){
        for model in [BoardModel::Model1Va2,BoardModel::Model1Va6,BoardModel::Model2Va1]{
            let mut a=GenesisBoard::new(model);
            let mut b=GenesisBoard::new(model);
            let ya=a.process([100.0,-100.0],48000.0);
            let yb=b.process([8.0,-8.0],48000.0);
            assert_eq!(ya,yb);
        }
    }
    #[test]fn non_finite_host_rate_treated_as_48000(){
        let mut a=GenesisBoard::new(BoardModel::Model1Va2);
        let mut b=GenesisBoard::new(BoardModel::Model1Va2);
        for i in 0..50{
            let x=[0.1*(i%7) as f32-0.3,-0.2];
            let ya=a.process(x,f32::NAN);
            let yb=b.process(x,48000.0);
            assert_eq!(ya,yb);
        }
    }
    #[test]fn out_of_range_host_rate_is_clamped(){
        let mut a=GenesisBoard::new(BoardModel::Model2Va1);
        let mut b=GenesisBoard::new(BoardModel::Model2Va1);
        let ya=a.process([0.2,-0.4],100.0);
        let yb=b.process([0.2,-0.4],8000.0);
        assert_eq!(ya,yb);
        let ya=a.process([0.2,-0.4],1.0e9);
        let yb=b.process([0.2,-0.4],384000.0);
        assert_eq!(ya,yb);
    }
    #[test]fn reset_restores_fresh_state(){
        let mut b=GenesisBoard::new(BoardModel::Model2Va1);
        for i in 0..100{ b.process([0.3,0.2*(i%3) as f32],48000.0); }
        b.reset();
        assert_eq!(b.model(),BoardModel::Model2Va1);
        let mut fresh=GenesisBoard::new(BoardModel::Model2Va1);
        assert_eq!(b.process([0.3,0.2],48000.0),fresh.process([0.3,0.2],48000.0));
    }
    #[test]fn set_model_with_same_model_preserves_state(){
        let mut a=GenesisBoard::new(BoardModel::Model1Va2);
        let mut b=GenesisBoard::new(BoardModel::Model1Va2);
        a.process([0.3,0.0],48000.0);
        b.process([0.3,0.0],48000.0);
        b.set_model(BoardModel::Model1Va2);
        assert_eq!(a.process([0.1,0.1],48000.0),b.process([0.1,0.1],48000.0));
    }
    #[test]fn set_model_with_different_model_resets_state(){
        let mut b=GenesisBoard::new(BoardModel::Model1Va2);
        for _i in 0..100{ b.process([0.3,0.2],48000.0); }
        b.set_model(BoardModel::Model1Va6);
        let mut fresh=GenesisBoard::new(BoardModel::Model1Va6);
        assert_eq!(b.process([0.3,0.2],48000.0),fresh.process([0.3,0.2],48000.0));
    }
    #[test]fn host_rate_change_resets_state(){
        let mut b=GenesisBoard::new(BoardModel::Model1Va2);
        for _i in 0..100{ b.process([0.3,0.2],48000.0); }
        let mut fresh=GenesisBoard::new(BoardModel::Model1Va2);
        assert_eq!(b.process([0.3,0.2],96000.0),fresh.process([0.3,0.2],96000.0));
    }
    #[test]fn zero_input_produces_zero_output(){
        for model in [BoardModel::Model1Va2,BoardModel::Model1Va6,BoardModel::Model2Va1]{
            let mut b=GenesisBoard::new(model);
            assert_eq!(b.process([0.0,0.0],48000.0),[0.0,0.0]);
        }
    }
    #[test]fn deterministic_for_same_inputs(){
        let mut a=GenesisBoard::new(BoardModel::Model1Va2);
        let mut b=GenesisBoard::new(BoardModel::Model1Va2);
        for i in 0..500{
            let x=[0.3*((i*7)%13) as f32/13.0-0.15,-0.2];
            assert_eq!(a.process(x,48000.0),b.process(x,48000.0));
        }
    }
    #[test]fn outputs_stay_finite_over_many_samples(){
        for model in [BoardModel::Model1Va2,BoardModel::Model1Va6,BoardModel::Model2Va1]{
            let mut b=GenesisBoard::new(model);
            for i in 0..5000{
                let x=[0.9*((i*3)%17) as f32/17.0-0.45,0.5];
                let y=b.process(x,48000.0);
                assert!(y[0].is_finite()&&y[1].is_finite());
            }
        }
    }
    #[test]fn model1va2_output_bounded_by_soft_tanh_gain(){
        // soft_tanh is bounded by 1.0, driven by a 0.96 gain and a 1.12 post-gain.
        let mut b=GenesisBoard::new(BoardModel::Model1Va2);
        for i in 0..2000{
            let x=[if i%64<32{8.0}else{-8.0},-8.0];
            let y=b.process(x,48000.0);
            assert!(y[0].abs()<=1.08);
        }
    }
    #[test]fn non_raw_models_are_distinguishable(){
        let mut outputs=[[0.0f32;2];3];
        for (i,model) in [BoardModel::Model1Va2,BoardModel::Model1Va6,BoardModel::Model2Va1].iter().enumerate(){
            let mut b=GenesisBoard::new(*model);
            for _j in 0..200{ b.process([0.3,0.1],48000.0); }
            outputs[i]=b.process([0.3,0.1],48000.0);
        }
        assert!(outputs[0]!=outputs[1]||outputs[0]!=outputs[2]||outputs[1]!=outputs[2]);
    }
}
