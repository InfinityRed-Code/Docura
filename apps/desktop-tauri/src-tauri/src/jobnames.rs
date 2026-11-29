//! Names of the print jobs sent to our printer.
//!
//! The PostScript the driver writes does not carry the name of the print
//! job (`%%Title: MSxpsPS`, always), and by the time the job file is
//! complete the spooler has forgotten the job. So a thread listens to the
//! printer's queue and notes the document name of every job that is added.
//! The spooler prints the jobs of a queue in order, one file after the
//! other on our port: the first job noted belongs to the first file.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// A name older than this belongs to a job that never produced a file.
const MAX_AGE: Duration = Duration::from_secs(30 * 60);

#[derive(Default)]
struct State {
    /// Job ids seen lately, so that a job is noted once.
    seen: VecDeque<u32>,
    pending: VecDeque<(Instant, String)>,
}

impl State {
    /// Note the jobs of the queue that are new.
    fn record(&mut self, jobs: &[(u32, String)], now: Instant) {
        for (id, name) in jobs {
            if self.seen.contains(id) {
                continue;
            }
            self.seen.push_back(*id);
            if self.seen.len() > 512 {
                self.seen.pop_front();
            }
            self.pending.push_back((now, name.clone()));
        }
    }

    /// The name for the job file that just arrived.
    fn take(&mut self, now: Instant) -> Option<String> {
        while let Some((at, _)) = self.pending.front() {
            if now.duration_since(*at) > MAX_AGE {
                self.pending.pop_front();
            } else {
                break;
            }
        }
        self.pending.pop_front().map(|(_, name)| name)
    }
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    f(guard.get_or_insert_with(State::default))
}

/// Name of the print job whose file was just taken from the port, if the
/// app saw the job being queued. Call once per job file, also for an empty
/// one (a cancelled job): each file uses up one name.
pub fn take() -> Option<String> {
    with_state(|s| s.take(Instant::now()))
}

/// Start listening to the queue of `printer`. Does nothing on systems
/// without the Windows spooler.
pub fn start(printer: String) {
    #[cfg(windows)]
    std::thread::spawn(move || windows_impl::listen(&printer));
    #[cfg(not(windows))]
    let _ = printer;
}

#[cfg(windows)]
mod windows_impl {
    use std::time::{Duration, Instant};

    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
    use windows::Win32::Graphics::Printing::{ClosePrinter, EnumJobsW, FindClosePrinterChangeNotification, FindFirstPrinterChangeNotification, FindNextPrinterChangeNotification, OpenPrinterW, JOB_INFO_1W, PRINTER_CHANGE_ADD_JOB, PRINTER_CHANGE_SET_JOB};
    use windows::Win32::System::Threading::WaitForSingleObject;

    /// The jobs in the queue: id and document name. `None`: the printer is
    /// gone.
    fn jobs(printer: HANDLE) -> Option<Vec<(u32, String)>> {
        let (mut needed, mut count) = (0u32, 0u32);
        // First call for the size, then with a buffer; the queue can grow
        // in between, so try a few times.
        let mut buf: Vec<u64> = Vec::new();
        for _ in 0..4 {
            let bytes = unsafe { std::slice::from_raw_parts_mut(buf.as_mut_ptr() as *mut u8, buf.len() * 8) };
            let ok = unsafe { EnumJobsW(printer, 0, 256, 1, if bytes.is_empty() { None } else { Some(bytes) }, &mut needed, &mut count) };
            if ok.is_ok() {
                let mut out = Vec::with_capacity(count as usize);
                let first = buf.as_ptr() as *const JOB_INFO_1W;
                for k in 0..count as usize {
                    // The buffer holds `count` records, and u64 storage is
                    // aligned for them.
                    let job = unsafe { &*first.add(k) };
                    let name = if job.pDocument.is_null() { String::new() } else { unsafe { job.pDocument.to_string() }.unwrap_or_default() };
                    out.push((job.JobId, name));
                }
                return Some(out);
            }
            if needed as usize <= buf.len() * 8 {
                return None;
            }
            buf = vec![0u64; (needed as usize).div_ceil(8) + 64];
        }
        None
    }

    fn note(printer: HANDLE) -> bool {
        match jobs(printer) {
            Some(list) => {
                super::with_state(|s| s.record(&list, Instant::now()));
                true
            }
            None => false,
        }
    }

    pub fn listen(printer: &str) {
        let wide: Vec<u16> = printer.encode_utf16().chain(std::iter::once(0)).collect();
        loop {
            let mut handle = HANDLE::default();
            let opened = unsafe { OpenPrinterW(PCWSTR(wide.as_ptr()), &mut handle, None) };
            if opened.is_err() || handle.is_invalid() {
                // Not installed (yet).
                std::thread::sleep(Duration::from_secs(10));
                continue;
            }
            let change = unsafe { FindFirstPrinterChangeNotification(handle, PRINTER_CHANGE_ADD_JOB | PRINTER_CHANGE_SET_JOB, 0, None) };
            if !change.is_invalid() {
                note(handle);
                loop {
                    let waited = unsafe { WaitForSingleObject(change, 30_000) };
                    if waited == WAIT_OBJECT_0 {
                        let mut what = 0u32;
                        let _ = unsafe { FindNextPrinterChangeNotification(change, Some(&mut what), None, None) };
                    } else if waited != WAIT_TIMEOUT {
                        break;
                    }
                    // Also after a timeout: it tells when the printer is gone.
                    if !note(handle) {
                        break;
                    }
                }
                let _ = unsafe { FindClosePrinterChangeNotification(change) };
            }
            let _ = unsafe { ClosePrinter(handle) };
            std::thread::sleep(Duration::from_secs(5));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_handed_out_in_the_order_of_the_queue() {
        let mut s = State::default();
        let t0 = Instant::now();
        s.record(&[(7, "Rechnung".into())], t0);
        // The same job reported again (its status changed), and a new one.
        s.record(&[(7, "Rechnung".into()), (8, "Angebot".into())], t0);
        assert_eq!(s.take(t0).as_deref(), Some("Rechnung"));
        // The queue no longer lists job 7; job 8 is not noted twice.
        s.record(&[(8, "Angebot".into())], t0);
        assert_eq!(s.take(t0).as_deref(), Some("Angebot"));
        assert_eq!(s.take(t0), None);
        // A name nobody collected does not end up on a job much later.
        s.record(&[(9, "Alt".into())], t0);
        s.record(&[(10, "Neu".into())], t0 + MAX_AGE);
        assert_eq!(s.take(t0 + MAX_AGE + Duration::from_secs(1)).as_deref(), Some("Neu"));
    }
}
