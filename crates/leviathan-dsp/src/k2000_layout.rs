// SPDX-License-Identifier: BSD-3-Clause
//! Structural slot contract, in F1..F4 order.
//! K2000 Musician's Guide ch. 26 documents the fixed wiring; ch. 14
//! documents function arities and PANNER/BAL AMP/final-mixer semantics.
//! This table models the renderer's supported block roles, informed by the
//! chart groups. Some single-slot groups are conservative supersets pending
//! chart-by-chart verification; it is not the final hardware legality table.
use super::DspFunc;
use DspFunc::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotRole {
    ThreeStage, TwoStage, TwoStageBasic, TonePair, ModPair, SplitModPair,
    Continuation, Single, SingleRestricted, Resonant, Mixer,
    Panner, SplitAmp, Amp, FinalMixer, SyncMaster, SyncSlave,
}

use SlotRole::{ThreeStage,TwoStage,TwoStageBasic,TonePair,ModPair,SplitModPair,Continuation,
    Single,SingleRestricted,Resonant,Mixer,SplitAmp,FinalMixer};
use SlotRole::{Panner as PanRole,Amp as AmpRole,SyncMaster as MasterRole,SyncSlave as SlaveRole};

/// Each entry describes occupied control pages, not four interchangeable
/// independent functions. In the split-amplifier representation F4 uses
/// the canonical Amp marker; F3 selects AMP U AMP L or BAL AMP.
pub const fn layout(algorithm:u8)->Option<[SlotRole;4]>{
    Some(match algorithm{
        1=>[ThreeStage,Continuation,Continuation,AmpRole],
        2=>[TwoStage,Continuation,PanRole,AmpRole],
        3=>[TwoStageBasic,Continuation,SplitAmp,AmpRole],
        4=>[TwoStage,Continuation,SingleRestricted,AmpRole],
        5=>[TwoStage,Continuation,Resonant,AmpRole],
        6|7=>[TwoStageBasic,Continuation,SingleRestricted,FinalMixer],
        8=>[Single,Single,SingleRestricted,AmpRole],
        9=>[Single,Single,Resonant,AmpRole],
        10|11|12=>[Single,Single,SingleRestricted,FinalMixer],
        13=>[Single,Single,PanRole,AmpRole],
        14|15=>[Single,Single,SplitAmp,AmpRole],
        16=>[Single,TonePair,Continuation,AmpRole],
        17=>[Single,ModPair,Continuation,AmpRole],
        18=>[Single,SplitModPair,Continuation,AmpRole],
        19=>[Resonant,ModPair,Continuation,AmpRole],
        20=>[Single,Mixer,SingleRestricted,AmpRole],
        21=>[Single,Mixer,Resonant,AmpRole],
        22|23=>[Single,Mixer,SingleRestricted,FinalMixer],
        24=>[Single,Mixer,PanRole,AmpRole],
        25=>[Single,Mixer,SplitAmp,AmpRole],
        26=>[MasterRole,SlaveRole,PanRole,AmpRole],
        27=>[MasterRole,SlaveRole,SingleRestricted,AmpRole],
        28=>[MasterRole,SlaveRole,Resonant,AmpRole],
        29|30=>[MasterRole,SlaveRole,SingleRestricted,FinalMixer],
        31=>[MasterRole,SlaveRole,SplitAmp,AmpRole],
        _=>return Option::None,
    })
}

impl SlotRole {
    pub const fn supports(self,f:DspFunc)->bool{
        match self{
            ThreeStage=>matches!(f,None|HiFreqStimulator|ParametricEq|SteepResonantBass|FourPoleLowpassSep|FourPoleHighpassSep|TwinPeaksBandpass|DoubleNotchSep),
            TwoStage=>matches!(f,None|TwoParamShaper|TwoPoleLowpass|BandpassFilt|NotchFilter|TwoPoleAllpass|ParaBass|ParaTreble|ParaMid),
            TwoStageBasic=>matches!(f,None|TwoParamShaper|TwoPoleLowpass|BandpassFilt|NotchFilter|TwoPoleAllpass),
            TonePair=>matches!(f,None|ParaBass|ParaTreble),
            ModPair=>matches!(f,None|ShapeModOsc|AmpModOsc),
            SplitModPair=>matches!(f,None|MulShapeModOsc|PlusShapeModOsc),
            Continuation=>matches!(f,None),
            Single=>matches!(f,None|Lopass|Hipass|Alpass|Gain|Shaper|Dist|Pwm|Sine|LfSin|Saw|LfSaw|Square|LfSqr|SinePlus|SawPlus|SwShp|SwDst|Wrap|NoisePlus|LpClip),
            SingleRestricted=>matches!(f,None|LpClip|SinePlus|NoisePlus|Lopass|Hipass|Alpass|Gain|Shaper|Dist|Sine|LfSin|SwShp|SawPlus|SwDst|Wrap),
            Resonant=>matches!(f,None|Lp2Res|Shape2|Band2|Notch2|Lopas2|Hipas2|LpGate),
            Mixer=>matches!(f,None|MulGain|PlusGain|XFade|AmpMod),
            PanRole=>matches!(f,Panner),
            SplitAmp=>matches!(f,AmpUAmpL|BalAmp),
            AmpRole=>matches!(f,Amp),
            FinalMixer=>matches!(f,MulAmp|PlusAmp|ShaperAmp),
            MasterRole=>matches!(f,SyncMaster),
            SlaveRole=>matches!(f,SyncSlave),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutError {
    Algorithm(u8),
    Block { slot:u8, function:DspFunc, role:SlotRole },
}
pub fn validate(algorithm:u8,blocks:[DspFunc;4])->Result<(),LayoutError>{
    let roles=layout(algorithm).ok_or(LayoutError::Algorithm(algorithm))?;
    for i in 0..4 {
        if !roles[i].supports(blocks[i]){
            return Err(LayoutError::Block{slot:i as u8+1,function:blocks[i],role:roles[i]});
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn numbered_macro_and_authored_programs_have_executable_block_assignments(){
        for alg in 1..=31 {
            let p=super::super::K2000Program::from_vast_macros(&[(alg as f32-0.5)/31.0,0.5,0.5,0.5,0.5,0.5,0.5,0.5]);
            assert_eq!(p.layers[0].algorithm,alg);
            assert_eq!(validate(alg,p.layers[0].blocks),Ok(()),"algorithm {alg}");
        }
        for preset in super::super::K2000Preset::ALL{
            for l in preset.build().layers.iter().filter(|l|l.zone.is_populated()){
                assert_eq!(validate(l.algorithm,l.blocks),Ok(()),"{preset:?}");
            }
        }
    }
    #[test]
    fn continuation_and_fixed_blocks_are_not_silent_bypass_choices(){
        assert_eq!(validate(1,[ParametricEq,None,None,Amp]),Ok(()));
        assert!(validate(1,[Lopass,None,None,Amp]).is_err());
        assert!(validate(1,[ParametricEq,Gain,None,Amp]).is_err());
        assert!(validate(2,[TwoPoleLowpass,None,None,Amp]).is_err());
        assert!(validate(26,[None,SyncSlave,Panner,Amp]).is_err());
        assert!(validate(32,[None;4]).is_err());
    }
}
