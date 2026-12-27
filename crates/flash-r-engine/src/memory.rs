use windows::Win32::System::Memory::{GetProcessHeap, HeapCompact};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
use windows::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};

/// Returns `(private_bytes, working_set_bytes, peak_working_set_bytes)` for this process.
pub fn current_memory_stats() -> (u64, u64, u64) {
    unsafe {
        let mut pmc = PROCESS_MEMORY_COUNTERS_EX {
            cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
            ..Default::default()
        };
        if GetProcessMemoryInfo(
            GetCurrentProcess(),
            (&mut pmc as *mut PROCESS_MEMORY_COUNTERS_EX).cast(),
            pmc.cb,
        )
        .is_ok()
        {
            (
                pmc.PrivateUsage as u64,
                pmc.WorkingSetSize as u64,
                pmc.PeakWorkingSetSize as u64,
            )
        } else {
            (0, 0, 0)
        }
    }
}

/// Perform a single-shot working-set trim (only call on deep-sleep entry or static idle,
/// never repeatedly inside a poll loop).
pub fn trim_working_set_once() {
    unsafe {
        let _ = HeapCompact(GetProcessHeap().unwrap_or_default(), windows::Win32::System::Memory::HEAP_FLAGS(0));
        let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}
