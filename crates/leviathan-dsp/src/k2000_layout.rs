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
    const ALL_FUNCS:[DspFunc;60]=[
        None,HiFreqStimulator,ParametricEq,SteepResonantBass,FourPoleLowpassSep,FourPoleHighpassSep,
        TwinPeaksBandpass,DoubleNotchSep,TwoPoleLowpass,BandpassFilt,NotchFilter,TwoPoleAllpass,
        ParaBass,ParaTreble,ParaMid,TwoParamShaper,ShapeModOsc,AmpModOsc,PlusShapeModOsc,MulShapeModOsc,
        AmpUAmpL,BalAmp,Lopass,Hipass,Alpass,LpClip,Lp2Res,Lopas2,Hipas2,Band2,Notch2,LpGate,
        Shaper,Shape2,Dist,Wrap,Pwm,Sine,LfSin,Saw,LfSaw,Square,LfSqr,SinePlus,SawPlus,NoisePlus,
        SwShp,SwDst,SyncMaster,SyncSlave,Gain,Panner,XFade,PlusGain,MulGain,AmpMod,
        Amp,PlusAmp,MulAmp,ShaperAmp,
    ];
    #[test]
    fn layout_is_none_outside_documented_range(){
        assert!(layout(0).is_none());
        assert!(layout(32).is_none());
        assert!(layout(255).is_none());
    }
    #[test]
    fn layout_is_some_with_four_roles_for_every_algorithm(){
        for alg in 1..=31u8{
            let roles=layout(alg).unwrap_or_else(||panic!("algorithm {alg}"));
            assert_eq!(roles.len(),4);
        }
        assert_eq!(layout(1),Some([ThreeStage,Continuation,Continuation,AmpRole]));
        assert_eq!(layout(26),Some([MasterRole,SlaveRole,PanRole,AmpRole]));
        assert_eq!(layout(6),layout(7),"algorithms 6 and 7 share a table");
        assert_ne!(layout(1),layout(2));
    }
    #[test]
    fn validate_rejects_unknown_algorithm_with_algorithm_error(){
        assert_eq!(validate(0,[None;4]),Err(LayoutError::Algorithm(0)));
        assert_eq!(validate(32,[None;4]),Err(LayoutError::Algorithm(32)));
        assert_eq!(validate(255,[None;4]),Err(LayoutError::Algorithm(255)));
    }
    #[test]
    fn validate_reports_1_based_slot_function_and_role(){
        assert_eq!(
            validate(1,[Lopass,None,None,Amp]),
            Err(LayoutError::Block{slot:1,function:Lopass,role:ThreeStage}),
        );
        assert_eq!(
            validate(2,[TwoPoleLowpass,None,None,Amp]),
            Err(LayoutError::Block{slot:3,function:None,role:PanRole}),
        );
        assert_eq!(
            validate(26,[SyncMaster,SyncSlave,None,Amp]),
            Err(LayoutError::Block{slot:3,function:None,role:PanRole}),
        );
    }
    #[test]
    fn validate_accepts_a_canonical_assignment_for_every_algorithm(){
        for alg in 1..=31u8{
            let roles=layout(alg).unwrap();
            let mut blocks=[None;4];
            for (i,role) in roles.iter().enumerate(){
                blocks[i]=ALL_FUNCS.iter().copied().find(|&f|role.supports(f))
                    .unwrap_or_else(||panic!("algorithm {alg} slot {} has no supported function",i+1));
            }
            assert_eq!(validate(alg,blocks),Ok(()),"algorithm {alg}");
        }
    }
    #[test]
    fn validate_is_deterministic_for_same_inputs(){
        let blocks=[ParametricEq,None,None,Amp];
        assert_eq!(validate(1,blocks),validate(1,blocks));
        assert_eq!(layout(1),layout(1));
    }
    #[test]
    fn continuation_slot_only_accepts_none(){
        assert!(Continuation.supports(None));
        for f in ALL_FUNCS.iter().copied().filter(|&f|f!=None){
            assert!(!Continuation.supports(f),"Continuation unexpectedly accepts {f:?}");
        }
        assert_eq!(validate(1,[None,None,None,Amp]),Ok(()));
        assert!(validate(1,[None,Gain,None,Amp]).is_err());
    }
    #[test]
    fn fixed_output_roles_only_accept_their_named_functions(){
        assert!(PanRole.supports(Panner));
        assert!(!PanRole.supports(Gain));
        assert!(AmpRole.supports(Amp));
        assert!(!AmpRole.supports(MulAmp));
        assert!(MasterRole.supports(SyncMaster));
        assert!(!MasterRole.supports(SyncSlave));
        assert!(SlaveRole.supports(SyncSlave));
        assert!(!SlaveRole.supports(SyncMaster));
        assert!(SplitAmp.supports(AmpUAmpL));
        assert!(SplitAmp.supports(BalAmp));
        assert!(!SplitAmp.supports(Amp));
        assert!(FinalMixer.supports(MulAmp));
        assert!(FinalMixer.supports(PlusAmp));
        assert!(FinalMixer.supports(ShaperAmp));
        assert!(!FinalMixer.supports(Amp));
    }
    #[test]
    fn tone_and_mod_pair_roles_accept_only_their_documented_functions(){
        assert!(TonePair.supports(ParaBass));
        assert!(TonePair.supports(ParaTreble));
        assert!(!TonePair.supports(ParaMid));
        assert!(ModPair.supports(ShapeModOsc));
        assert!(ModPair.supports(AmpModOsc));
        assert!(!ModPair.supports(PlusShapeModOsc));
        assert!(!ModPair.supports(MulShapeModOsc));
        assert!(SplitModPair.supports(PlusShapeModOsc));
        assert!(SplitModPair.supports(MulShapeModOsc));
        assert!(!SplitModPair.supports(ShapeModOsc));
        assert!(!SplitModPair.supports(AmpModOsc));
    }
    #[test]
    fn two_stage_roles_differ_in_tone_pair_and_mod_osc_acceptance(){
        assert!(TwoStage.supports(ParaBass));
        assert!(TwoStage.supports(ParaTreble));
        assert!(TwoStage.supports(ParaMid));
        assert!(!TwoStageBasic.supports(ParaBass));
        assert!(!TwoStageBasic.supports(ParaTreble));
        assert!(!TwoStageBasic.supports(ParaMid));
        assert!(TwoStageBasic.supports(TwoParamShaper));
        assert!(TwoStageBasic.supports(TwoPoleAllpass));
        assert!(!TwoStageBasic.supports(ShapeModOsc));
    }
    #[test]
    fn single_roles_accept_documented_subset_and_reject_others(){
        for f in [Lopass,Hipass,Alpass,Gain,Shaper,Dist,Sine,LfSin,Saw,LfSaw,Square,LfSqr,Pwm,Wrap,SwShp,SwDst,SinePlus,SawPlus,NoisePlus,LpClip]{
            assert!(Single.supports(f),"Single should accept {f:?}");
        }
        for f in [Lopass,Hipass,Alpass,Gain,Shaper,Dist,Sine,LfSin,LpClip,SinePlus,NoisePlus,SwShp,SawPlus,SwDst,Wrap]{
            assert!(SingleRestricted.supports(f),"SingleRestricted should accept {f:?}");
        }
        assert!(!SingleRestricted.supports(Saw));
        assert!(!SingleRestricted.supports(Pwm));
        assert!(!SingleRestricted.supports(Square));
        assert!(!SingleRestricted.supports(Lp2Res));
        assert!(!SingleRestricted.supports(Panner));
        assert!(Resonant.supports(Lp2Res));
        assert!(Resonant.supports(LpGate));
        assert!(!Resonant.supports(Lopass));
        assert!(Mixer.supports(MulGain));
        assert!(Mixer.supports(PlusGain));
        assert!(Mixer.supports(XFade));
        assert!(Mixer.supports(AmpMod));
        assert!(!Mixer.supports(Gain));
    }
    #[test]
    fn three_stage_role_accepts_only_documented_three_slot_functions(){
        for f in [HiFreqStimulator,ParametricEq,SteepResonantBass,FourPoleLowpassSep,FourPoleHighpassSep,TwinPeaksBandpass,DoubleNotchSep]{
            assert!(ThreeStage.supports(f),"ThreeStage should accept {f:?}");
        }
        assert!(!ThreeStage.supports(TwoPoleLowpass));
        assert!(!ThreeStage.supports(Lopass));
    }
    #[test]
    fn split_wire_and_final_mixer_algorithms_validate_with_matching_functions(){
        assert_eq!(validate(2,[TwoPoleLowpass,None,Panner,Amp]),Ok(()));
        assert_eq!(validate(3,[TwoPoleLowpass,None,AmpUAmpL,Amp]),Ok(()));
        assert_eq!(validate(3,[TwoPoleLowpass,None,Amp,Amp]),Err(LayoutError::Block{slot:3,function:Amp,role:SplitAmp}));
        assert_eq!(validate(13,[None,None,Panner,Amp]),Ok(()));
        assert_eq!(validate(14,[None,None,AmpUAmpL,Amp]),Ok(()));
        assert_eq!(validate(24,[None,None,Panner,Amp]),Ok(()));
        assert_eq!(validate(31,[SyncMaster,SyncSlave,BalAmp,Amp]),Ok(()));
        assert_eq!(validate(29,[SyncMaster,SyncSlave,None,MulAmp]),Ok(()));
        assert_eq!(validate(29,[SyncMaster,SyncSlave,None,Amp]),Err(LayoutError::Block{slot:4,function:Amp,role:FinalMixer}));
    }
}
