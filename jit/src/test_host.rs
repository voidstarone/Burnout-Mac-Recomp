//! Stand-ins for the symbols the port runtime (`runtime/static_jit.c`) provides,
//! so that unit tests can link and execute compiled code without the runtime.
//! Test builds only.
use core::ffi::c_char;

#[no_mangle]
extern "C" fn ub_machine_yield() -> i32 {
    0
}
#[no_mangle]
extern "C" fn recomp_hook(_va: u32) {}
#[no_mangle]
extern "C" fn ub_jit_fatal_unimpl(va: u32, _desc: *const c_char) -> ! {
    panic!("unimplemented guest instruction at {va:#010x}");
}
#[no_mangle]
extern "C" fn port_cpuid(_leaf: u32, _subleaf: u32) {}
#[no_mangle]
extern "C" fn ub_jit_try_host(_va: u32, _expected_ret: u32, _next_va: *mut u32, _abandoned: *mut i32) -> i32 {
    0
}
#[no_mangle]
extern "C" fn ub_jit_is_override_va(_va: u32) -> i32 {
    0
}
#[no_mangle]
extern "C" fn ub_jit_is_dyn_va(_va: u32) -> i32 {
    0
}
#[no_mangle]
extern "C" fn ub_jit_fatal_unresolved(va: u32, from: u32) -> ! {
    panic!("unresolved guest target {va:#010x} from {from:#010x}");
}
