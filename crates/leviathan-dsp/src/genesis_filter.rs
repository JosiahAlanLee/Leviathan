//! Private filter primitives shared by independent Genesis effect modules.
use core::f32::consts::PI;
pub(crate) fn sample_rate(rate:f32)->f32 {
    if rate.is_finite(){rate.clamp(8000.0,384000.0)}else{48000.0}
}
pub(crate) fn finite_input(x:f32)->f32 {
    if x.is_finite(){x.clamp(-8.0,8.0)}else{0.0}
}
pub(crate) fn flush(x:f32)->f32 {if x.abs()<1.0e-20{0.0}else{x}}
pub(crate) fn soft_tanh(x:f32)->f32 {
    let c=x.clamp(-3.0,3.0);let c2=c*c;c*(27.0+c2)/(27.0+9.0*c2)
}
pub(crate) fn svf_g(fc:f32,sr:f32)->f32 {
    let w=PI*fc.clamp(5.0,0.42*sr)/sr;let w2=w*w;let w4=w2*w2;
    w*(105.0-10.0*w2)/(105.0-45.0*w2+w4)
}
#[derive(Clone,Copy,Debug,Default)]
pub(crate) struct Svf {i1:f32,i2:f32}
impl Svf {
    pub(crate) fn step(&mut self,x:f32,g:f32,k:f32)->(f32,f32,f32){
        let a=1.0/(1.0+g*(g+k));let b=g*a;let c=g*b;
        let v=x-self.i2;let bp=a*self.i1+b*v;
        let lp=self.i2+b*self.i1+c*v;
        self.i1=flush(2.0*bp-self.i1);self.i2=flush(2.0*lp-self.i2);
        (lp,bp,x-k*bp-lp)
    }
}
