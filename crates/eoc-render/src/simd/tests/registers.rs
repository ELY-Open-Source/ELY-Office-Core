//! Calls the assembly scan with known values in the callee-saved vector registers.
use std::arch::asm;

use super::super::assembly;

#[repr(C)]
struct Call {
    bytes: [u8; 200],
    found: usize,
    stack: usize,
}

extern "C" fn scan(call: &mut Call) {
    let marker = std::hint::black_box(0u128);
    call.stack = std::ptr::from_ref(&marker).addr();
    // SAFETY: the caller checked `Backend::Assembly`.
    call.found = unsafe { assembly::find_any(&call.bytes, b",\"\r\n\0") };
}

fn call() -> Call {
    let mut bytes = [b'x'; 200];
    bytes[170] = b',';
    Call {
        bytes,
        found: 0,
        stack: 1,
    }
}

#[cfg(all(target_arch = "x86_64", windows))]
#[test]
fn assembly_keeps_saved_registers_stack_and_float_control() {
    if super::Backend::Assembly.check().is_err() {
        return;
    }
    let mut call = call();
    let mut saved = [0u128; 10];
    let expected: [u128; 10] = std::array::from_fn(|i| u128::MAX / (i as u128 + 3));
    let mut general = [11u64, 12, 13, 14, 15];
    let (mut before, mut after) = (0u32, 0u32);
    // SAFETY: win64 call with 32 bytes of shadow space on the aligned stack. rdi holds the buffers.
    unsafe {
        asm!(
            "stmxcsr [{before}]",
            "movups xmm6, [rdi]", "movups xmm7, [rdi + 16]", "movups xmm8, [rdi + 32]",
            "movups xmm9, [rdi + 48]", "movups xmm10, [rdi + 64]", "movups xmm11, [rdi + 80]",
            "movups xmm12, [rdi + 96]", "movups xmm13, [rdi + 112]", "movups xmm14, [rdi + 128]",
            "movups xmm15, [rdi + 144]",
            "sub rsp, 32", "call {scan}", "add rsp, 32",
            "movups [rsi], xmm6", "movups [rsi + 16], xmm7", "movups [rsi + 32], xmm8",
            "movups [rsi + 48], xmm9", "movups [rsi + 64], xmm10", "movups [rsi + 80], xmm11",
            "movups [rsi + 96], xmm12", "movups [rsi + 112], xmm13", "movups [rsi + 128], xmm14",
            "movups [rsi + 144], xmm15",
            "stmxcsr [r12]",
            scan = sym scan,
            before = in(reg) &raw mut before,
            in("rcx") &raw mut call,
            in("rdi") expected.as_ptr(),
            in("rsi") saved.as_mut_ptr(),
            in("r12") &raw mut after,
            inout("r13") general[0],
            inout("r14") general[1],
            inout("r15") general[2],
            out("xmm6") _, out("xmm7") _, out("xmm8") _, out("xmm9") _, out("xmm10") _,
            out("xmm11") _, out("xmm12") _, out("xmm13") _, out("xmm14") _, out("xmm15") _,
            clobber_abi("C"),
        );
    }
    assert_eq!((call.found, call.stack % 16), (170, 0));
    assert_eq!(saved, expected);
    assert_eq!(general, [11, 12, 13, 14, 15]);
    assert_eq!(before, after);
}

#[cfg(target_arch = "aarch64")]
#[test]
fn assembly_keeps_saved_registers_stack_and_float_control() {
    if super::Backend::Assembly.check().is_err() {
        return;
    }
    let mut call = call();
    let mut saved = [0u64; 8];
    let expected: [u64; 8] = std::array::from_fn(|i| u64::MAX / (i as u64 + 3));
    let (before, after): (u64, u64);
    // SAFETY: AAPCS64 call on the aligned stack. x20 to x23 survive the call.
    unsafe {
        asm!(
            "mrs x22, fpcr",
            "ldp d8, d9, [x20]", "ldp d10, d11, [x20, #16]",
            "ldp d12, d13, [x20, #32]", "ldp d14, d15, [x20, #48]",
            "bl {scan}",
            "stp d8, d9, [x21]", "stp d10, d11, [x21, #16]",
            "stp d12, d13, [x21, #32]", "stp d14, d15, [x21, #48]",
            "mrs x23, fpcr",
            scan = sym scan,
            out("x22") before,
            out("x23") after,
            in("x0") &raw mut call,
            in("x20") expected.as_ptr(),
            in("x21") saved.as_mut_ptr(),
            out("v8") _, out("v9") _, out("v10") _, out("v11") _,
            out("v12") _, out("v13") _, out("v14") _, out("v15") _,
            clobber_abi("C"),
        );
    }
    assert_eq!((call.found, call.stack % 16), (170, 0));
    assert_eq!(saved, expected);
    assert_eq!(before, after);
}
