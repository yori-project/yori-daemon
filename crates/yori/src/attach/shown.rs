//! What the person's window shows of the terminal: the bytes passed
//! straight through while it fits, or the part of the client's copy of
//! the screen that does, following the cursor.

use super::clipboard;
use super::crop::{self, Cropper, Origin};
use super::look::Look;
use super::scan::Scan;
use anyhow::Result;
use std::io::Write;

/// Clears `yori attach`'s own alternate screen before a redraw.
const CLEAR: &[u8] = b"\x1b[0m\x1b[H\x1b[2J";

/// What the person's window shows of the terminal.
pub(super) struct Shown {
    /// Our copy of the terminal's screen, at the terminal's size.
    pub(super) copy: yori_vt::Screen,
    /// The program's output as sequences: what it changes of the look,
    /// and what still reaches a cropped window.
    scan: Scan,
    /// Takes clipboard reads out of what passes straight through.
    reads: clipboard::Reads,
    /// A cropped window has output it doesn't show yet (`draw_now`).
    dirty: bool,
    /// The person's window, as it was last fitted.
    pub(super) window: (u16, u16),
    /// The crop, while the window is smaller than the terminal: which cell
    /// of the screen is at its top left. `None` while it fits and the
    /// program's bytes pass straight through.
    pub(super) crop: Option<Origin>,
    /// Whether the person drives, as last fitted: a driver isn't cropped.
    driving: bool,
    cropper: Cropper,
}

impl Shown {
    pub(super) fn new(size: (u16, u16)) -> Result<Self> {
        Ok(Shown {
            copy: yori_vt::Screen::new(size.0, size.1)?,
            scan: Scan::default(),
            reads: clipboard::Reads::default(),
            dirty: false,
            window: crate::term_size(),
            crop: None,
            driving: false,
            cropper: Cropper::default(),
        })
    }

    pub(super) fn size(&self) -> (u16, u16) {
        self.copy.size()
    }

    /// A redraw from the daemon (`Attached`, `Screen`): the copy starts
    /// again from it, as a fresh terminal of `size` would show it.
    pub(super) fn redraw(
        &mut self,
        out: &mut impl Write,
        look: &mut Look,
        size: (u16, u16),
        redraw: &[u8],
    ) -> Result<()> {
        self.copy = yori_vt::Screen::new(size.0, size.1)?;
        self.copy.feed(redraw);
        self.copy.take_events();
        let fits = self.driving || crop::fits(self.window, size);
        self.crop = (!fits).then_some(self.crop.unwrap_or_default());
        self.paint(out, look, redraw)
    }

    /// Bring the window to what the copy shows, given a redraw of it.
    /// First the window is prepared: the person's own look back (the
    /// redraw sets the program's again) and, when the bytes pass straight
    /// through, its alternate screen cleared.
    fn paint(&mut self, out: &mut impl Write, look: &mut Look, redraw: &[u8]) -> Result<()> {
        out.write_all(&look.undo())?;
        // The redraw ends mid-sequence if the output did: the live output
        // after it is read on from there.
        self.scan = Scan::default();
        self.reads = clipboard::Reads::default();
        let tokens = self.scan.feed(redraw);
        look.note(&tokens);
        match self.crop {
            None => {
                out.write_all(CLEAR)?;
                out.write_all(&self.reads.filter(redraw))?;
            }
            Some(_) => {
                out.write_all(crop::DRAWING_RESET)?;
                for t in &tokens {
                    if let Some(bytes) = crop::passes(t) {
                        out.write_all(&bytes)?;
                    }
                }
                self.draw(out)?;
            }
        }
        out.flush()?;
        Ok(())
    }

    /// The program's output. True if it set the window title. A cropped
    /// window isn't drawn here: `draw_now` draws it once for a batch.
    /// The focus report for the program, if it asked for them (its mode
    /// 1004, as the window's copy of its screen has it).
    pub(super) fn focus_report(&self, gained: bool) -> Option<Vec<u8>> {
        self.copy.focus_report(gained)
    }

    pub(super) fn output(&mut self, out: &mut impl Write, look: &mut Look, bytes: &[u8]) -> Result<bool> {
        self.copy.feed(bytes);
        let tokens = self.scan.feed(bytes);
        look.note(&tokens);
        match self.crop {
            // Straight through, but never a clipboard read.
            None => out.write_all(&self.reads.filter(bytes))?,
            Some(_) => {
                for t in &tokens {
                    if let Some(bytes) = crop::passes(t) {
                        out.write_all(&bytes)?;
                    }
                }
                self.dirty = true;
            }
        }
        out.flush()?;
        Ok(self.copy.take_events().iter().any(|e| matches!(e, yori_vt::Event::Title(_))))
    }

    /// Whether a cropped window has output it doesn't show yet.
    pub(super) fn must_draw(&self) -> bool {
        self.dirty
    }

    /// Draw a cropped window that has output it doesn't show yet.
    pub(super) fn draw_now(&mut self, out: &mut impl Write) -> Result<()> {
        if self.dirty && self.crop.is_some() {
            self.draw(out)?;
            out.flush()?;
        }
        self.dirty = false;
        Ok(())
    }

    /// Draw the cropped window, following the cursor.
    fn draw(&mut self, out: &mut impl Write) -> Result<()> {
        let at = crop::follow(self.crop.unwrap_or_default(), self.copy.cursor(), self.copy.size(), self.window);
        self.crop = Some(at);
        self.dirty = false;
        out.write_all(&self.cropper.render(&self.copy, at, self.window))?;
        Ok(())
    }

    /// The terminal is now `size` and the window `window`: crop, stop
    /// cropping, or redraw at the new size, as needed. A driver is never
    /// cropped: their terminal follows their window, and any difference
    /// lasts only until the daemon has resized it (while they drag the
    /// window's edge, say).
    pub(super) fn refit(
        &mut self,
        out: &mut impl Write,
        look: &mut Look,
        size: (u16, u16),
        window: (u16, u16),
        driving: bool,
    ) -> Result<()> {
        let resized = size != self.copy.size();
        if resized {
            // The daemon's screen reflowed the same way (same library).
            self.copy.resize(size.0, size.1)?;
        }
        self.window = window;
        self.driving = driving;
        match (driving || crop::fits(window, size), self.crop) {
            (false, None) => {
                self.crop = Some(Origin::default());
                let redraw = self.copy.redraw();
                self.paint(out, look, &redraw)
            }
            (false, Some(_)) => {
                self.draw(out)?;
                out.flush()?;
                Ok(())
            }
            (true, Some(_)) => {
                self.crop = None;
                let redraw = self.copy.redraw();
                self.paint(out, look, &redraw)
            }
            // Passing through, and it still fits: a terminal that changed
            // size is drawn again exactly (its screen reflowed; the window,
            // on its alternate screen, didn't).
            (true, None) if resized => {
                let redraw = self.copy.redraw();
                self.paint(out, look, &redraw)
            }
            (true, None) => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests;
