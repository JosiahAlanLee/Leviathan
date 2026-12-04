// SPDX-License-Identifier: BSD-3-Clause
// Copyright (c) 2026 Josiah Lee and Leviathan contributors.

//! Shared bounded arithmetic for standalone Jungle processors.
pub(crate) fn rate(v:f32)->f32{finite(v,48000.0,8000.0,384000.0)}
pub(crate) fn finite(v:f32,default:f32,lo:f32,hi:f32)->f32{
    if v.is_finite(){v.clamp(lo,hi)}else{default.clamp(lo,hi)}
}
pub(crate) fn sample(v:f32)->f32{finite(v,0.0,-8.0,8.0)}
pub(crate) fn hann(phase:f64)->f32{
    // Exact endpoints, then use the existing polynomial oscillator.
    let p=phase.clamp(0.0,1.0);
    if p==0.0||p==1.0{0.0}else if p==0.5{1.0}else{(0.5-0.5*crate::voice::cosine(p as f32)).clamp(0.0,1.0)}
}
pub(crate) fn wrap(pos:f64,len:f64)->f64{
    if len<=0.0||!pos.is_finite(){return 0.0;}
    let r=pos%len;
    if r<0.0{r+len}else{r}
}
pub(crate) fn read_pcm(pcm:&[i16],pos:f64,looping:bool)->f32{
    if pcm.is_empty()||!pos.is_finite(){return 0.0;}
    let len=pcm.len();
    let p=if looping{wrap(pos,len as f64)}else{
        if pos<0.0||pos>=len as f64{return 0.0;}
        pos
    };
    let i=(p as usize).min(len-1);
    let frac=(p-i as f64) as f32;
    let a=f32::from(pcm[i])/32768.0;
    let b=if i+1<len{f32::from(pcm[i+1])/32768.0}else if looping{f32::from(pcm[0])/32768.0}else{0.0};
    a+(b-a)*frac
}
