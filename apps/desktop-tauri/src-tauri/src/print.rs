//! Printing an open document. The app shows its own print dialog
//! (`ui/src/print.ts`); this module lists the printers, reads and changes
//! their settings and sends the chosen pages to the printer, each page
//! rasterised by the PDF engine.
//!
//! The platform-independent decisions (which page goes on which side, where
//! it lands on the paper) are plain functions; `win` talks to the spooler.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize)]
pub struct PrinterEntry {
    pub name: String,
    pub is_default: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Duplex {
    Off,
    /// Turned over the long edge (like a book).
    Long,
    /// Turned over the short edge (like a pad).
    Short,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Orientation {
    /// Every page as it is: the paper turns with the page.
    Auto,
    Portrait,
    Landscape,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scaling {
    /// As large as the printable area allows.
    Fit,
    /// Actual size, but pages larger than the printable area are reduced.
    Shrink,
    /// Actual size, always.
    Actual,
}

/// The settings that both the app's dialog and the printer driver know.
#[derive(Debug, Clone, Copy, Deserialize)]
pub struct Choices {
    pub copies: u16,
    pub collate: bool,
    pub color: bool,
    pub duplex: Duplex,
    pub orientation: Orientation,
}

/// What a printer can do and what it is set to.
#[derive(Debug, Clone, Serialize)]
pub struct PrinterOptions {
    pub can_color: bool,
    pub can_duplex: bool,
    pub copies: u16,
    pub collate: bool,
    pub color: bool,
    pub duplex: Duplex,
    /// Set when the user picked an orientation in the driver's own dialog.
    pub orientation: Option<Orientation>,
    /// Name of the paper size, as the driver calls it (may be empty).
    pub paper: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PrintJob {
    pub printer: String,
    /// Zero-based pages in the order they are printed.
    pub pages: Vec<u32>,
    #[serde(flatten)]
    pub choices: Choices,
    pub scaling: Scaling,
    /// Name of the job in the print queue.
    pub title: String,
}

/// The sides to send when the app makes the copies itself (the driver
/// cannot): `None` is an empty side, so that with duplex no copy starts on
/// the back of the one before.
#[cfg_attr(not(windows), allow(dead_code))]
fn sides(pages: &[u32], copies: u16, collate: bool, duplex: bool) -> Vec<Option<u32>> {
    let one: Vec<Option<u32>> = pages.iter().copied().map(Some).collect();
    if copies <= 1 {
        return one;
    }
    // What is repeated as a whole: the document, or one sheet.
    let unit = match (collate, duplex) {
        (true, _) => one.len().max(1),
        (false, true) => 2,
        (false, false) => 1,
    };
    let mut out = Vec::new();
    for block in one.chunks(unit) {
        for copy in 0..copies {
            out.extend_from_slice(block);
            let last = copy + 1 == copies && block.last() == one.last();
            if duplex && block.len() % 2 == 1 && !last {
                out.push(None);
            }
        }
    }
    out
}

/// The paper as the printer's device context describes it, in device pixels.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Clone, Copy)]
struct Paper {
    dpi: (i32, i32),
    /// Size of the printable area; drawing coordinates start at its corner.
    printable: (i32, i32),
    /// Size of the whole sheet.
    sheet: (i32, i32),
    /// Printable area's corner on the sheet.
    margin: (i32, i32),
}

#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Placement {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

/// Where a page of `w_pt` x `h_pt` goes on the paper.
#[cfg_attr(not(windows), allow(dead_code))]
fn place(w_pt: f32, h_pt: f32, paper: &Paper, scaling: Scaling) -> Placement {
    let actual_w = (w_pt / 72.0).max(0.01) * paper.dpi.0 as f32;
    let actual_h = (h_pt / 72.0).max(0.01) * paper.dpi.1 as f32;
    let fit = (paper.printable.0 as f32 / actual_w).min(paper.printable.1 as f32 / actual_h);
    // Reduced pages use the printable area; pages at actual size are
    // centered on the sheet, so that an A4 page lies exactly on A4 paper.
    let reduced = scaling == Scaling::Fit || (scaling == Scaling::Shrink && fit < 1.0);
    let scale = if reduced { fit } else { 1.0 };
    let w = ((actual_w * scale).round() as i32).max(1);
    let h = ((actual_h * scale).round() as i32).max(1);
    let (x, y) = if reduced {
        ((paper.printable.0 - w) / 2, (paper.printable.1 - h) / 2)
    } else {
        ((paper.sheet.0 - w) / 2 - paper.margin.0, (paper.sheet.1 - h) / 2 - paper.margin.1)
    };
    Placement { x, y, w, h }
}

/// PDFium's RGBA to the BGRA of a Windows bitmap, in shades of gray if asked.
#[cfg_attr(not(windows), allow(dead_code))]
fn to_bgra(rgba: &mut [u8], color: bool) {
    for px in rgba.as_chunks_mut::<4>().0 {
        if color {
            px.swap(0, 2);
        } else {
            let luma = (px[0] as u32 * 299 + px[1] as u32 * 587 + px[2] as u32 * 114 + 500) / 1000;
            px[..3].fill(luma as u8);
        }
    }
}

#[cfg(windows)]
pub use win::{list_printers, print, printer_options, printer_properties};

#[cfg(not(windows))]
mod unsupported {
    use super::*;
    use pdf_core::PdfEngine;
    use pdf_types::DocumentId;

    const MESSAGE: &str = "printing is not supported on this platform";

    pub fn list_printers() -> Result<Vec<PrinterEntry>, String> {
        Err(MESSAGE.into())
    }
    pub fn printer_options(_printer: &str) -> Result<PrinterOptions, String> {
        Err(MESSAGE.into())
    }
    pub fn printer_properties(_printer: &str, _choices: Choices, _owner: isize) -> Result<Option<PrinterOptions>, String> {
        Err(MESSAGE.into())
    }
    pub fn print(_engine: &dyn PdfEngine, _doc: DocumentId, _job: &PrintJob) -> Result<bool, String> {
        Err(MESSAGE.into())
    }
}
#[cfg(not(windows))]
pub use unsupported::{list_printers, print, printer_options, printer_properties};

#[cfg(windows)]
mod win {
    use std::collections::HashMap;
    use std::ffi::c_void;
    use std::mem::{offset_of, size_of};

    use parking_lot::Mutex;
    use pdf_core::{PdfEngine, RenderRequest};
    use pdf_types::{DocumentId, PageIndex, Rotation, ZoomLevel};
    use windows::core::{PCWSTR, PWSTR};
    use windows::Win32::Foundation::{GetLastError, ERROR_CANCELLED, HWND};
    use windows::Win32::Graphics::Gdi::{
        CreateDCW, DeleteDC, GetDeviceCaps, ResetDCW, StretchDIBits, BITMAPINFO, BITMAPINFOHEADER,
        BI_RGB, DEVMODEW, DEVMODE_COLOR, DEVMODE_DUPLEX, DIB_RGB_COLORS,
        DMCOLLATE_FALSE, DMCOLLATE_TRUE, DMCOLOR_COLOR, DMCOLOR_MONOCHROME, DMDUP_HORIZONTAL,
        DMDUP_SIMPLEX, DMDUP_VERTICAL, DM_COLLATE, DM_COLOR, DM_COPIES, DM_DUPLEX, DM_IN_BUFFER,
        DM_IN_PROMPT, DM_ORIENTATION, DM_OUT_BUFFER, HDC, HORZRES, LOGPIXELSX, LOGPIXELSY,
        PHYSICALHEIGHT, PHYSICALOFFSETX, PHYSICALOFFSETY, PHYSICALWIDTH, SRCCOPY, VERTRES,
    };
    use windows::Win32::Graphics::Printing::{
        ClosePrinter, DocumentPropertiesW, EnumPrintersW, GetDefaultPrinterW, OpenPrinterW,
        PRINTER_ENUM_CONNECTIONS, PRINTER_ENUM_LOCAL, PRINTER_HANDLE, PRINTER_INFO_4W,
    };
    use windows::Win32::Storage::Xps::{
        AbortDoc, DeviceCapabilitiesW, EndDoc, EndPage, StartDocW, StartPage, DC_COLLATE,
        DC_COLORDEVICE, DC_COPIES, DC_DUPLEX, DOCINFOW, PRINTER_DEVICE_CAPABILITIES,
    };

    use super::*;

    /// Cap the rasterised page to this many pixels on the longest edge to
    /// keep memory bounded while staying well above visual print quality
    /// (~340 DPI on A4).
    const MAX_RENDER_PX: f32 = 4000.0;

    const ORIENT_PORTRAIT: i16 = 1;
    const ORIENT_LANDSCAPE: i16 = 2;
    const IDOK: i32 = 1;

    /// Settings confirmed in a driver's own dialog (paper, tray, quality …),
    /// by printer. They last until the app is closed, like in other apps,
    /// and never change the printer's defaults in Windows.
    static CONFIRMED: Mutex<Option<HashMap<String, DevMode>>> = Mutex::new(None);

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// A DEVMODE with the driver's private data behind it.
    #[derive(Clone)]
    struct DevMode {
        /// u64 for the alignment. At least `size_of::<DEVMODEW>()` bytes.
        buf: Vec<u64>,
    }

    impl DevMode {
        fn zeroed(bytes: usize) -> Self {
            Self { buf: vec![0; bytes.max(size_of::<DEVMODEW>()).div_ceil(8)] }
        }
        fn as_ptr(&self) -> *const DEVMODEW {
            self.buf.as_ptr().cast()
        }
        fn as_mut_ptr(&mut self) -> *mut DEVMODEW {
            self.buf.as_mut_ptr().cast()
        }
        fn get(&self) -> &DEVMODEW {
            // SAFETY: large enough and aligned by construction; every bit
            // pattern is a valid DEVMODEW (integers only).
            unsafe { &*self.as_ptr() }
        }
        fn get_mut(&mut self) -> &mut DEVMODEW {
            // SAFETY: as in `get`.
            unsafe { &mut *self.as_mut_ptr() }
        }

        fn orientation(&self) -> i16 {
            // SAFETY: integers in every variant of the union.
            unsafe { self.get().Anonymous1.Anonymous1.dmOrientation }
        }
        fn set_orientation(&mut self, value: i16) {
            let dm = self.get_mut();
            dm.Anonymous1.Anonymous1.dmOrientation = value;
            dm.dmFields |= DM_ORIENTATION;
        }
        fn copies(&self) -> u16 {
            // SAFETY: as in `orientation`.
            unsafe { self.get().Anonymous1.Anonymous1.dmCopies }.max(1) as u16
        }
        fn set_copies(&mut self, copies: u16, collate: bool) {
            let dm = self.get_mut();
            dm.Anonymous1.Anonymous1.dmCopies = copies.clamp(1, i16::MAX as u16) as i16;
            dm.dmCollate = if collate { DMCOLLATE_TRUE } else { DMCOLLATE_FALSE };
            dm.dmFields |= DM_COPIES | DM_COLLATE;
        }
        fn duplex(&self) -> Duplex {
            let dm = self.get();
            match dm.dmDuplex {
                DMDUP_VERTICAL if dm.dmFields.contains(DM_DUPLEX) => Duplex::Long,
                DMDUP_HORIZONTAL if dm.dmFields.contains(DM_DUPLEX) => Duplex::Short,
                _ => Duplex::Off,
            }
        }
        fn set_duplex(&mut self, duplex: Duplex) {
            let value: DEVMODE_DUPLEX = match duplex {
                Duplex::Off => DMDUP_SIMPLEX,
                Duplex::Long => DMDUP_VERTICAL,
                Duplex::Short => DMDUP_HORIZONTAL,
            };
            let dm = self.get_mut();
            dm.dmDuplex = value;
            dm.dmFields |= DM_DUPLEX;
        }
        fn color(&self) -> bool {
            let dm = self.get();
            !(dm.dmFields.contains(DM_COLOR) && dm.dmColor == DMCOLOR_MONOCHROME)
        }
        fn set_color(&mut self, color: bool) {
            let value: DEVMODE_COLOR = if color { DMCOLOR_COLOR } else { DMCOLOR_MONOCHROME };
            let dm = self.get_mut();
            dm.dmColor = value;
            dm.dmFields |= DM_COLOR;
        }
        fn paper(&self) -> String {
            let name = self.get().dmFormName;
            let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
            String::from_utf16_lossy(&name[..end]).trim().to_string()
        }
    }

    /// An open printer.
    struct Printer {
        handle: PRINTER_HANDLE,
        name: String,
        name_w: Vec<u16>,
    }

    impl Drop for Printer {
        fn drop(&mut self) {
            // SAFETY: opened in `open`, closed only here.
            let _ = unsafe { ClosePrinter(self.handle) };
        }
    }

    impl Printer {
        fn open(name: &str) -> Result<Self, String> {
            let name_w = wide(name);
            let mut handle = PRINTER_HANDLE::default();
            // SAFETY: `name_w` is NUL-terminated and outlives the call.
            unsafe { OpenPrinterW(PCWSTR(name_w.as_ptr()), &mut handle, None) }
                .map_err(|_| format!("printer not available: {name}"))?;
            Ok(Self { handle, name: name.to_string(), name_w })
        }

        fn name_ptr(&self) -> PCWSTR {
            PCWSTR(self.name_w.as_ptr())
        }

        /// Runs `input` (or the printer's current settings) through the
        /// driver, which returns a complete and consistent DEVMODE.
        /// `prompt`: the driver shows its dialog. `None` = cancelled there.
        fn document_properties(&self, input: Option<&DevMode>, prompt: Option<HWND>) -> Result<Option<DevMode>, String> {
            let failed = || format!("printer not available: {}", self.name);
            let owner = prompt.unwrap_or_default();
            // SAFETY: handle and name are live; mode 0 only asks for the size.
            let size = unsafe { DocumentPropertiesW(Some(owner), self.handle, self.name_ptr(), None, None, 0) };
            if size <= 0 {
                return Err(failed());
            }
            let mut out = DevMode::zeroed(size as usize);
            let mut mode = DM_OUT_BUFFER.0;
            if input.is_some() {
                mode |= DM_IN_BUFFER.0;
            }
            if prompt.is_some() {
                mode |= DM_IN_PROMPT.0;
            }
            // SAFETY: `out` has the size the driver asked for; `input` came
            // from the same function for this printer.
            let res = unsafe {
                DocumentPropertiesW(
                    Some(owner),
                    self.handle,
                    self.name_ptr(),
                    Some(out.as_mut_ptr()),
                    input.map(DevMode::as_ptr),
                    mode,
                )
            };
            match res {
                IDOK => Ok(Some(out)),
                r if r >= 0 && prompt.is_some() => Ok(None),
                _ => Err(failed()),
            }
        }

        /// The settings to start from: those confirmed in the driver's
        /// dialog during this session, else the printer's own.
        fn settings(&self) -> Result<DevMode, String> {
            let confirmed = CONFIRMED.lock().as_ref().and_then(|m| m.get(&self.name).cloned());
            // A driver replaced since then may refuse the old settings.
            if let Some(Ok(Some(dm))) = confirmed.map(|dm| self.document_properties(Some(&dm), None)) {
                return Ok(dm);
            }
            self.merge(None)
        }

        fn merge(&self, input: Option<&DevMode>) -> Result<DevMode, String> {
            self.document_properties(input, None)?
                .ok_or_else(|| format!("printer not available: {}", self.name))
        }

        fn capability(&self, which: PRINTER_DEVICE_CAPABILITIES, dm: &DevMode) -> i32 {
            // SAFETY: none of the capabilities asked for writes to a buffer.
            unsafe { DeviceCapabilitiesW(self.name_ptr(), PCWSTR::null(), which, None, Some(dm.as_ptr())) }
        }

        fn options(&self, dm: &DevMode) -> PrinterOptions {
            let can_color = self.capability(DC_COLORDEVICE, dm) == 1;
            let can_duplex = self.capability(DC_DUPLEX, dm) == 1;
            PrinterOptions {
                can_color,
                can_duplex,
                copies: dm.copies(),
                collate: dm.get().dmCollate == DMCOLLATE_TRUE,
                color: can_color && dm.color(),
                duplex: if can_duplex { dm.duplex() } else { Duplex::Off },
                orientation: None,
                paper: dm.paper(),
            }
        }
    }

    pub fn list_printers() -> Result<Vec<PrinterEntry>, String> {
        let flags = PRINTER_ENUM_LOCAL | PRINTER_ENUM_CONNECTIONS;
        let mut buf: Vec<u64> = Vec::new();
        let (mut needed, mut count) = (0u32, 0u32);
        // A printer may be added between the two calls: ask again then.
        for attempt in 0.. {
            // SAFETY: any initialised u64 buffer is a valid byte slice.
            let bytes = unsafe { std::slice::from_raw_parts_mut(buf.as_mut_ptr().cast::<u8>(), buf.len() * 8) };
            let bytes = (!bytes.is_empty()).then_some(bytes);
            // SAFETY: the slice carries its length; level 4 = PRINTER_INFO_4W.
            let res = unsafe { EnumPrintersW(flags, PCWSTR::null(), 4, bytes, &mut needed, &mut count) };
            match res {
                Ok(()) => break,
                Err(_) if attempt < 3 && needed as usize > buf.len() * 8 => {
                    buf = vec![0; (needed as usize).div_ceil(8)];
                }
                Err(e) => return Err(format!("printer list: {e}")),
            }
        }

        let default = default_printer();
        let mut out = Vec::with_capacity(count as usize);
        for i in 0..count as usize {
            // SAFETY: the spooler wrote `count` entries to the start of
            // `buf`, with their strings behind them.
            let name = unsafe {
                let info = &*buf.as_ptr().cast::<PRINTER_INFO_4W>().add(i);
                if info.pPrinterName.is_null() {
                    continue;
                }
                info.pPrinterName.to_string().unwrap_or_default()
            };
            out.push(PrinterEntry { is_default: default.as_deref() == Some(name.as_str()), name });
        }
        out.sort_by_key(|p| p.name.to_lowercase());
        Ok(out)
    }

    fn default_printer() -> Option<String> {
        let mut len = 0u32;
        // SAFETY: without a buffer only the length is written.
        let _ = unsafe { GetDefaultPrinterW(None, &mut len) };
        if len == 0 {
            return None;
        }
        let mut buf = vec![0u16; len as usize];
        // SAFETY: `len` is the size of `buf` in characters.
        if !unsafe { GetDefaultPrinterW(Some(PWSTR(buf.as_mut_ptr())), &mut len) }.as_bool() {
            return None;
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..end]))
    }

    pub fn printer_options(printer: &str) -> Result<PrinterOptions, String> {
        let p = Printer::open(printer)?;
        Ok(p.options(&p.settings()?))
    }

    /// The driver's own settings dialog, starting from what is chosen in the
    /// app's. `None` = cancelled.
    pub fn printer_properties(printer: &str, choices: Choices, owner: isize) -> Result<Option<PrinterOptions>, String> {
        let p = Printer::open(printer)?;
        let mut dm = p.settings()?;
        apply(&mut dm, &choices);
        dm.set_copies(choices.copies, choices.collate);
        let before = p.merge(Some(&dm))?;
        let Some(after) = p.document_properties(Some(&before), Some(HWND(owner as *mut c_void)))? else {
            return Ok(None);
        };
        let mut options = p.options(&after);
        if after.orientation() != before.orientation() {
            options.orientation = Some(match after.orientation() {
                ORIENT_LANDSCAPE => Orientation::Landscape,
                _ => Orientation::Portrait,
            });
        }
        CONFIRMED.lock().get_or_insert_default().insert(p.name.clone(), after);
        Ok(Some(options))
    }

    /// Everything but the copies, which `print` may have to make itself.
    fn apply(dm: &mut DevMode, choices: &Choices) {
        dm.set_color(choices.color);
        dm.set_duplex(choices.duplex);
        match choices.orientation {
            Orientation::Auto => {}
            Orientation::Portrait => dm.set_orientation(ORIENT_PORTRAIT),
            Orientation::Landscape => dm.set_orientation(ORIENT_LANDSCAPE),
        }
    }

    /// The printer's device context.
    struct Dc(HDC);

    impl Drop for Dc {
        fn drop(&mut self) {
            // SAFETY: created in `print`, deleted only here.
            let _ = unsafe { DeleteDC(self.0) };
        }
    }

    impl Dc {
        fn paper(&self) -> Paper {
            // SAFETY: the device context is live.
            let cap = |i| unsafe { GetDeviceCaps(Some(self.0), i) };
            let printable = (cap(HORZRES).max(1), cap(VERTRES).max(1));
            Paper {
                dpi: (cap(LOGPIXELSX).max(72), cap(LOGPIXELSY).max(72)),
                printable,
                sheet: (cap(PHYSICALWIDTH).max(printable.0), cap(PHYSICALHEIGHT).max(printable.1)),
                margin: (cap(PHYSICALOFFSETX).max(0), cap(PHYSICALOFFSETY).max(0)),
            }
        }
    }

    /// Print the job. `false`: cancelled in a dialog of the printer (e.g.
    /// the file name question of "Microsoft Print to PDF").
    pub fn print(engine: &dyn PdfEngine, doc: DocumentId, job: &PrintJob) -> Result<bool, String> {
        print_to(engine, doc, job, None)
    }

    /// `output`: file that receives the printer's data instead of its port.
    pub(super) fn print_to(engine: &dyn PdfEngine, doc: DocumentId, job: &PrintJob, output: Option<&str>) -> Result<bool, String> {
        let count = engine.page_count(doc).map_err(|e| e.to_string())?;
        if job.pages.is_empty() {
            return Err("no ranges specified".into());
        }
        if let Some(p) = job.pages.iter().find(|&&p| p >= count) {
            return Err(format!("page index {p} out of range (pages: {count})"));
        }

        let printer = Printer::open(&job.printer)?;
        let mut dm = printer.settings()?;
        apply(&mut dm, &job.choices);

        // Copies: the driver's business if it can, else pages are sent again.
        let copies = job.choices.copies.max(1);
        let collate = job.choices.collate;
        let by_driver = copies == 1
            || (printer.capability(DC_COPIES, &dm) >= copies as i32
                && (!collate || printer.capability(DC_COLLATE, &dm) == 1));
        dm.set_copies(if by_driver { copies } else { 1 }, collate);

        // The paper turns with the page, so the first page sets it up.
        let size_of_page = |p: u32| engine.page_size(doc, PageIndex(p)).map_err(|e| e.to_string());
        let wanted = |p: u32, now: i16| -> Result<i16, String> {
            if job.choices.orientation != Orientation::Auto {
                return Ok(now);
            }
            let sz = size_of_page(p)?;
            Ok(if sz.width_pt > sz.height_pt {
                ORIENT_LANDSCAPE
            } else if sz.width_pt < sz.height_pt {
                ORIENT_PORTRAIT
            } else {
                now
            })
        };
        let mut orientation = wanted(job.pages[0], dm.orientation())?;
        dm.set_orientation(orientation);
        let mut dm = printer.merge(Some(&dm))?;

        let duplex = dm.duplex() != Duplex::Off;
        let sequence = sides(&job.pages, if by_driver { 1 } else { copies }, collate, duplex);

        // SAFETY: name and DEVMODE are live; the DEVMODE is the driver's own.
        let hdc = unsafe { CreateDCW(PCWSTR::null(), printer.name_ptr(), PCWSTR::null(), Some(dm.as_ptr())) };
        if hdc.is_invalid() {
            return Err(format!("printer not available: {}", job.printer));
        }
        let dc = Dc(hdc);

        let title = wide(&job.title);
        let output_w = output.map(wide);
        let info = DOCINFOW {
            cbSize: size_of::<DOCINFOW>() as i32,
            lpszDocName: PCWSTR(title.as_ptr()),
            lpszOutput: output_w.as_ref().map_or(PCWSTR::null(), |o| PCWSTR(o.as_ptr())),
            ..Default::default()
        };
        // SAFETY: the strings outlive the call.
        if unsafe { StartDocW(dc.0, &info) } <= 0 {
            // SAFETY: reads the thread's last error.
            let e = unsafe { GetLastError() };
            if e == ERROR_CANCELLED {
                return Ok(false);
            }
            return Err(format!("print job refused: {}", windows::core::Error::from(e).message()));
        }

        let mut send = || -> Result<(), String> {
            let mut paper = dc.paper();
            for side in &sequence {
                if let Some(p) = *side {
                    let want = wanted(p, orientation)?;
                    if want != orientation {
                        dm.set_orientation(want);
                        dm = printer.merge(Some(&dm))?;
                        // SAFETY: between two pages, with the driver's DEVMODE.
                        if unsafe { ResetDCW(dc.0, dm.as_ptr()) }.is_invalid() {
                            return Err("print job refused: ResetDC".into());
                        }
                        orientation = want;
                        paper = dc.paper();
                    }
                }
                let page = match *side {
                    Some(p) => Some(render(engine, doc, p, size_of_page(p)?, &paper, job)?),
                    None => None,
                };
                // SAFETY: a document is started; the bitmap is live.
                unsafe {
                    if StartPage(dc.0) <= 0 {
                        return Err("print job refused: StartPage".into());
                    }
                    if let Some(page) = &page {
                        page.draw(dc.0)?;
                    }
                    if EndPage(dc.0) <= 0 {
                        return Err("print job refused: EndPage".into());
                    }
                }
            }
            Ok(())
        };
        let sent = send();
        // SAFETY: ends the document started above. A failed job is taken
        // back instead of being printed in part.
        unsafe {
            match sent {
                Ok(()) if EndDoc(dc.0) > 0 => Ok(true),
                Ok(()) => Err("print job refused: EndDoc".into()),
                Err(e) => {
                    AbortDoc(dc.0);
                    Err(e)
                }
            }
        }
    }

    struct Bitmap {
        bgra: Vec<u8>,
        w: i32,
        h: i32,
        at: Placement,
    }

    fn render(
        engine: &dyn PdfEngine,
        doc: DocumentId,
        page: u32,
        size: pdf_types::PageSize,
        paper: &Paper,
        job: &PrintJob,
    ) -> Result<Bitmap, String> {
        let at = place(size.width_pt, size.height_pt, paper, job.scaling);
        // Rasterise at the printer's resolution (capped).
        let cap = (MAX_RENDER_PX / at.w.max(at.h) as f32).min(1.0);
        let zoom = (at.w as f32 * cap / size.width_pt).max(0.01);
        let rendered = engine
            .render(RenderRequest { document: doc, page: PageIndex(page), zoom: ZoomLevel(zoom), rotation: Rotation::R0 })
            .map_err(|e| e.to_string())?;
        let mut bgra = rendered.rgba;
        // Many drivers ignore the black-and-white setting: the page itself
        // is gray then, so no color ink is used either way.
        to_bgra(&mut bgra, job.choices.color);
        Ok(Bitmap { bgra, w: rendered.width_px as i32, h: rendered.height_px as i32, at })
    }

    impl Bitmap {
        /// SAFETY: `hdc` must be a printer context with a started page.
        unsafe fn draw(&self, hdc: HDC) -> Result<(), String> {
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: self.w,
                    biHeight: -self.h, // top-down
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let lines = StretchDIBits(
                hdc,
                self.at.x,
                self.at.y,
                self.at.w,
                self.at.h,
                0,
                0,
                self.w,
                self.h,
                Some(self.bgra.as_ptr() as *const c_void),
                &bmi,
                DIB_RGB_COLORS,
                SRCCOPY,
            );
            if lines == 0 {
                return Err("print job refused: StretchDIBits".into());
            }
            Ok(())
        }
    }

    // `dmFields` and what follows must lie inside the smallest buffer.
    const _: () = assert!(offset_of!(DEVMODEW, dmFormName) < size_of::<DEVMODEW>());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_made_by_the_app() {
        let p = |v: &[i32]| v.iter().map(|&n| (n >= 0).then_some(n as u32)).collect::<Vec<_>>();
        assert_eq!(sides(&[0, 1, 2], 1, true, true), p(&[0, 1, 2]));
        assert_eq!(sides(&[0, 1, 2], 2, true, false), p(&[0, 1, 2, 0, 1, 2]));
        assert_eq!(sides(&[0, 1, 2], 2, false, false), p(&[0, 0, 1, 1, 2, 2]));
        // Duplex: the second copy starts on a new sheet.
        assert_eq!(sides(&[0, 1, 2], 2, true, true), p(&[0, 1, 2, -1, 0, 1, 2]));
        assert_eq!(sides(&[0, 1, 2], 2, false, true), p(&[0, 1, 0, 1, 2, -1, 2]));
    }

    /// A4 at 600 dpi with a margin of 100 pixels all around.
    const A4: Paper = Paper { dpi: (600, 600), printable: (4760, 6816), sheet: (4960, 7016), margin: (100, 100) };

    #[test]
    fn placement_on_the_paper() {
        let (w, h) = (595.2, 841.92);
        let fit = place(w, h, &A4, Scaling::Fit);
        assert!(fit.w <= 4760 && fit.h <= 6816 && fit.w >= 4759, "{fit:?}");
        // An A4 page at actual size covers the sheet, margins included.
        assert_eq!(place(w, h, &A4, Scaling::Actual), Placement { x: -100, y: -100, w: 4960, h: 7016 });
        // "Shrink" reduces it to the printable area …
        assert_eq!(place(w, h, &A4, Scaling::Shrink), fit);
        // … but leaves a small page alone, which "Fit" enlarges.
        let small = place(144.0, 72.0, &A4, Scaling::Shrink);
        assert_eq!((small.w, small.h), (1200, 600));
        assert_eq!((small.x, small.y), ((4960 - 1200) / 2 - 100, (7016 - 600) / 2 - 100));
        assert_eq!(place(144.0, 72.0, &A4, Scaling::Fit).w, 4760);
    }

    #[test]
    fn black_and_white_has_no_color() {
        let mut px = [255, 0, 0, 255, 10, 20, 30, 255];
        to_bgra(&mut px, true);
        assert_eq!(px, [0, 0, 255, 255, 30, 20, 10, 255]);
        let mut px = [255, 0, 0, 255, 255, 255, 255, 255];
        to_bgra(&mut px, false);
        assert_eq!(px, [76, 76, 76, 255, 255, 255, 255, 255]);
    }

    /// Prints through "Microsoft Print to PDF" into a file, without any
    /// dialog, and reads the result back. Needs that printer, so it is run
    /// by hand: `cargo test -p desktop-tauri print_to_file -- --ignored`.
    /// Windows may make that printer the default one: set yours again.
    #[cfg(windows)]
    #[test]
    #[ignore = "needs the printer Microsoft Print to PDF"]
    fn print_to_file() {
        use lopdf::{dictionary, Document, Object, Stream};
        use pdf_core::{PdfEngine, RenderRequest};
        use pdf_types::{PageIndex, Rotation, ZoomLevel};

        // Four pages: red, green, blue (landscape), red.
        let mut src = Document::with_version("1.7");
        let root = src.new_object_id();
        let specs = [("1 0 0", 595, 842), ("0 1 0", 595, 842), ("0 0 1", 842, 595), ("1 0 0", 595, 842)];
        let kids: Vec<Object> = specs
            .iter()
            .map(|(rgb, w, h)| {
                let body = format!("{rgb} rg 100 100 {} {} re f", w - 200, h - 200);
                let content = src.add_object(Stream::new(dictionary! {}, body.into_bytes()));
                src.add_object(dictionary! {
                    "Type" => "Page", "Parent" => root, "Contents" => content,
                    "MediaBox" => vec![0.into(), 0.into(), (*w).into(), (*h).into()],
                })
                .into()
            })
            .collect();
        src.objects.insert(root, dictionary! { "Type" => "Pages", "Count" => 4, "Kids" => kids }.into());
        let catalog = src.add_object(dictionary! { "Type" => "Catalog", "Pages" => root });
        src.trailer.set("Root", catalog);
        let mut bytes = Vec::new();
        src.save_to(&mut bytes).unwrap();

        let engine = pdf_pdfium::PdfiumEngine::new().expect("pdfium.dll");
        let doc = engine.open_bytes(bytes).unwrap();
        let dir = std::env::temp_dir().join(format!("docura-print-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();

        // Printed file as (landscape?, color in the middle) per page.
        let run = |name: &str, pages: &[u32], copies: u16, color: bool, orientation: Orientation| {
            let out = dir.join(name);
            let job = PrintJob {
                printer: "Microsoft Print to PDF".into(),
                pages: pages.to_vec(),
                choices: Choices { copies, collate: true, color, duplex: Duplex::Off, orientation },
                scaling: Scaling::Fit,
                title: "Docura Test".into(),
            };
            assert!(win::print_to(&engine, doc, &job, Some(out.to_str().unwrap())).unwrap());
            // The spooler writes the file after EndDoc.
            let mut printed = None;
            for _ in 0..100 {
                std::thread::sleep(std::time::Duration::from_millis(200));
                if let Some(d) = std::fs::read(&out).ok().and_then(|b| engine.open_bytes(b).ok()) {
                    printed = Some(d);
                    break;
                }
            }
            let printed = printed.expect("printed file");
            (0..engine.page_count(printed).unwrap())
                .map(|i| {
                    let size = engine.page_size(printed, PageIndex(i)).unwrap();
                    let img = engine
                        .render(RenderRequest { document: printed, page: PageIndex(i), zoom: ZoomLevel(0.2), rotation: Rotation::R0 })
                        .unwrap();
                    let at = ((img.height_px / 2 * img.width_px + img.width_px / 2) * 4) as usize;
                    (size.width_pt > size.height_pt, [img.rgba[at], img.rgba[at + 1], img.rgba[at + 2]])
                })
                .collect::<Vec<_>>()
        };
        let near = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(x, y)| x.abs_diff(y) < 12);

        // Pages 2 and 3 only, in color; the paper turns for the landscape one.
        let got = run("range.pdf", &[1, 2], 1, true, Orientation::Auto);
        assert_eq!(got.len(), 2, "{got:?}");
        assert!(!got[0].0 && near(got[0].1, [0, 255, 0]), "{got:?}");
        assert!(got[1].0 && near(got[1].1, [0, 0, 255]), "{got:?}");

        // Black and white, two copies, always portrait.
        let got = run("gray.pdf", &[0, 2], 2, false, Orientation::Portrait);
        assert_eq!(got.len(), 4, "{got:?}");
        for (landscape, c) in &got {
            assert!(!landscape && c[0].abs_diff(c[1]) < 3 && c[1].abs_diff(c[2]) < 3 && c[0] < 120, "{got:?}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
