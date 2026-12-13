//! Boxed storage for the eight Ion lane machines, outside the rack.

use leviathan_dsp::ion_lane::{self, IonLanes};
use std::cell::{RefCell, RefMut};

pub struct IonLaneHost {
    state: RefCell<Box<IonLanes>>,
}

impl IonLaneHost {
    pub fn new(rate: f32) -> Self {
        Self { state: RefCell::new(crate::init_box(|slot| IonLanes::init(slot, rate))) }
    }

    pub fn reset(&self) {
        self.state.borrow_mut().reset();
    }

    pub fn set_program(&self, lane: usize, program: &leviathan_dsp::ion::IonProgram) {
        self.state.borrow_mut().set_program(lane, Some(program));
    }

    pub fn set_wheels(&self, lane: usize, wheels: [f32; 3]) {
        self.state.borrow_mut().set_wheels(lane, wheels);
    }

    pub fn set_programs(&self, programs: Option<&leviathan_dsp::ion_lane::IonPrograms>) {
        self.state.borrow_mut().set_programs(programs);
    }
}

impl ion_lane::Host for IonLaneHost {
    fn lanes(&self) -> RefMut<'_, IonLanes> {
        RefMut::map(self.state.borrow_mut(), |state| &mut **state)
    }
}
