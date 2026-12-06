//! Field-wise initialization of caller-owned DSP state with bounded stack use.

use core::mem::{needs_drop, MaybeUninit};
use core::ptr;

macro_rules! init_fields {
    ($slot:expr, Self { $($(#[$attr:meta])* $field:ident $op:tt $value:expr,)* }) => {{
        // An exhaustive pattern catches missing or repeated fields. State that
        // needs dropping would require cleanup if an initializer panicked.
        let _: fn(Self) = |Self { $($(#[$attr])* $field: _,)* }| {};
        const { assert!(!core::mem::needs_drop::<Self>()); }
        let slot: &mut core::mem::MaybeUninit<Self> = $slot;
        let dest = slot.as_mut_ptr();
        $(
            $(#[$attr])*
            // SAFETY: dest is aligned, writable, and each field is written once.
            unsafe {
                init_fields!(@field (&raw mut (*dest).$field) $op $value);
            }
        )*
        // SAFETY: The exhaustive field list has been initialized.
        unsafe { slot.assume_init_mut() }
    }};
    (@field ($dest:expr) : $value:expr) => { $dest.write($value) };
    (@field ($dest:expr) => $init:expr) => { $crate::init::field($dest, $init) };
}

/// # Safety
/// The pointer must be aligned and valid for writes of T.
pub(crate) unsafe fn field<T>(
    dest: *mut T,
    init: impl FnOnce(&mut MaybeUninit<T>) -> &mut T,
) {
    // SAFETY: MaybeUninit has the same layout as T and permits uninitialized bytes.
    let slot = unsafe { &mut *dest.cast::<MaybeUninit<T>>() };
    assert!(ptr::eq(dest, init(slot)));
}

pub(crate) fn array<T, const N: usize>(
    slot: &mut MaybeUninit<[T; N]>,
    mut make: impl FnMut(usize) -> T,
) -> &mut [T; N] {
    array_with(slot, |slot, index| slot.write(make(index)))
}

pub(crate) fn array_with<T, const N: usize>(
    slot: &mut MaybeUninit<[T; N]>,
    mut init: impl FnMut(&mut MaybeUninit<T>, usize) -> &mut T,
) -> &mut [T; N] {
    const { assert!(!needs_drop::<T>()); }
    let elements = slot.as_mut_ptr().cast::<T>();
    for index in 0..N {
        // SAFETY: The array has N aligned, writable elements of type T.
        unsafe { field(elements.add(index), |slot| init(slot, index)) };
    }
    // SAFETY: Every element was written.
    unsafe { slot.assume_init_mut() }
}

pub(crate) fn copy<'a, T: Copy>(slot: &'a mut MaybeUninit<T>, value: &T) -> &'a mut T {
    // SAFETY: The slot is valid for a T and the references cannot overlap.
    unsafe {
        ptr::copy_nonoverlapping(value, slot.as_mut_ptr(), 1);
        slot.assume_init_mut()
    }
}
