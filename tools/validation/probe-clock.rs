// Test-only C bridge to the native replay clock. Keep it out of the player ABI.
#[unsafe(no_mangle)]
pub extern "C" fn probe_set_clock() -> bool {
    director64_runtime::director::calendar::set_probe_date("2027-01-01")
}
