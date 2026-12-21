//! Native Instruments Traktor Kontrol S2 MK2 (USB 17CC:1320): its HID reports
//! as MIDI, and MIDI as its lamps.
//!
//! The S2 MK2 is HID only: no MIDI mode.  Rather than a second mapping
//! system, it is translated here into MIDI messages of our own choosing, so
//! the rest of OpenDeck (controllers.toml, the `s2` preset, LEDs, MIDI
//! learn, opendeck-hub) treats it like any MIDI controller.
//!
//! Report layout: facts from Mixxx's `Traktor-Kontrol-S2-MK2-hid-scripts.js`
//! (offsets count the report ID as byte 0), checked against the unit.
//!
//! - Report 0x01 ("short"): buttons as bits in bytes 9..15, and each jog as
//!   a 32-bit field (deck A at 1, deck B at 5) whose low byte is the wheel's
//!   position (wrapping) and whose top 16 bits are a running timestamp.
//!   Taking bytes 1..3 as one counter (as a first attempt here once did)
//!   mixes the timestamp into the position: the jog then moves on its own.
//! - Report 0x02 ("long"): 4-bit relative encoders in nibbles of bytes 1..4,
//!   and every fader and knob as a 16-bit little-endian value, 0..4095.
//! - Output 0x80 (37 bytes) and 0x81 (32 bytes): one brightness byte
//!   (0..0x7F) per lamp, the pads as R, G, B.
//!
//! The MIDI it speaks (and the `s2` preset in OpenDeck maps):
//!
//! | | channel 0 = deck A, 1 = deck B (FX unit 1 / 2) | |
//! |---|---|---|
//! | notes | 1 play, 2 cue, 3 sync, 4 shift, 5-8 pads 1-4, 9 loop in, 10 loop out, 11 remix, 12 flux, 13 left encoder push, 14 right encoder push, 15 jog touch, 16 load, 17 top encoder push, 18 PFL, 19 FX focus, 20-22 FX 1-3, 23 FX unit 1 on this channel, 24 FX unit 2 on this channel | |
//! | CCs (relative, 1..63 up / 65..127 down) | 1 jog, 2 left encoder, 3 right encoder, 4 top encoder | |
//! | CCs (absolute, 7-bit) | 7 volume, 8 EQ high, 9 EQ mid, 10 EQ low, 11 FX mix, 12-14 FX knobs 1-3 | |
//! | pitch bend | the tempo fader, all 12 bits (-8192..8188) | |
//! | channel 2 | notes 1 maximise library, 2 talkover; CCs 1 crossfader, 2 cue mix, 3 sampler gain, 4 browse (relative) | |
//!
//! Lamps: Note On to the same channel and note as the button, velocity =
//! brightness (0..127; 0 is off).  Pads light white.

/// The S2 MK2's USB vendor and product.
pub const VID: u16 = 0x17CC;
pub const PID: u16 = 0x1320;

const SHORT: u8 = 0x01;
const LONG: u8 = 0x02;

/// A button: (report byte, bit mask, MIDI channel, note).
const BUTTONS: &[(usize, u8, u8, u8)] = &[
    // Deck A.
    (0x0B, 0x01, 0, 1), (0x0B, 0x02, 0, 2), (0x0B, 0x04, 0, 3), (0x0B, 0x08, 0, 4),
    (0x0B, 0x80, 0, 5), (0x0B, 0x40, 0, 6), (0x0B, 0x20, 0, 7), (0x0B, 0x10, 0, 8),
    (0x0C, 0x40, 0, 9), (0x0C, 0x80, 0, 10), (0x0C, 0x02, 0, 11), (0x0C, 0x20, 0, 12),
    (0x0F, 0x01, 0, 13), (0x0F, 0x02, 0, 14), (0x0A, 0x01, 0, 15), (0x0C, 0x08, 0, 16),
    (0x0D, 0x40, 0, 17), (0x0C, 0x10, 0, 18),
    // Deck B.
    (0x09, 0x01, 1, 1), (0x09, 0x02, 1, 2), (0x09, 0x04, 1, 3), (0x09, 0x08, 1, 4),
    (0x09, 0x80, 1, 5), (0x09, 0x40, 1, 6), (0x09, 0x20, 1, 7), (0x09, 0x10, 1, 8),
    (0x0A, 0x40, 1, 9), (0x0A, 0x80, 1, 10), (0x0C, 0x01, 1, 11), (0x0A, 0x20, 1, 12),
    (0x0F, 0x08, 1, 13), (0x0F, 0x10, 1, 14), (0x0A, 0x02, 1, 15), (0x0C, 0x04, 1, 16),
    (0x0D, 0x80, 1, 17), (0x0A, 0x10, 1, 18),
    // FX unit 1 (channel 0) and 2 (channel 1): focus, buttons 1-3, assign.
    (0x0E, 0x10, 0, 19), (0x0E, 0x80, 0, 20), (0x0E, 0x40, 0, 21), (0x0E, 0x20, 0, 22),
    (0x0D, 0x04, 1, 19), (0x0D, 0x20, 1, 20), (0x0D, 0x10, 1, 21), (0x0D, 0x08, 1, 22),
    (0x0E, 0x08, 0, 23), (0x0E, 0x04, 0, 24), (0x0E, 0x02, 1, 23), (0x0E, 0x01, 1, 24),
    // Shared.
    (0x0F, 0x04, 2, 1), (0x0A, 0x08, 2, 2),
];

/// An encoder in report 0x02: (byte, high nibble?, channel, CC).
const ENCODERS: &[(usize, bool, u8, u8)] = &[
    (0x01, false, 0, 2), (0x01, true, 0, 3), (0x03, true, 0, 4),
    (0x02, true, 1, 2), (0x03, false, 1, 3), (0x04, false, 1, 4),
    (0x02, false, 2, 4),
];

/// A 12-bit value in report 0x02: (offset, channel, CC); CC 0xFF = pitch bend.
const FADERS: &[(usize, u8, u8)] = &[
    (0x07, 0, 0xFF), (0x09, 1, 0xFF),
    // EQ: high at the lower offset (on the unit, 0x27 is HI and 0x2B LOW).
    (0x13, 0, 7), (0x27, 0, 8), (0x29, 0, 9), (0x2B, 0, 10),
    (0x15, 1, 7), (0x2D, 1, 8), (0x2F, 1, 9), (0x31, 1, 10),
    (0x17, 0, 11), (0x19, 0, 12), (0x1B, 0, 13), (0x1D, 0, 14),
    (0x1F, 1, 11), (0x21, 1, 12), (0x23, 1, 13), (0x25, 1, 14),
    (0x05, 2, 1), (0x0B, 2, 2), (0x0D, 2, 3),
];

/// The jogs: (offset of the position byte, channel).
const JOGS: &[(usize, u8)] = &[(0x01, 0), (0x05, 1)];

/// A lamp: (channel, note) → (output report, offset counting the ID as 0).
/// Pads are three offsets (R, G, B).
const LAMPS: &[(u8, u8, u8, &[usize])] = &[
    (0, 4, 0x81, &[0x19]), (0, 3, 0x81, &[0x1A]), (0, 2, 0x81, &[0x1B]), (0, 1, 0x81, &[0x1C]),
    (1, 4, 0x81, &[0x1D]), (1, 3, 0x81, &[0x1E]), (1, 2, 0x81, &[0x1F]), (1, 1, 0x81, &[0x20]),
    (0, 5, 0x81, &[0x01, 0x02, 0x03]), (0, 6, 0x81, &[0x04, 0x05, 0x06]),
    (0, 7, 0x81, &[0x07, 0x08, 0x09]), (0, 8, 0x81, &[0x0A, 0x0B, 0x0C]),
    (1, 5, 0x81, &[0x0D, 0x0E, 0x0F]), (1, 6, 0x81, &[0x10, 0x11, 0x12]),
    (1, 7, 0x81, &[0x13, 0x14, 0x15]), (1, 8, 0x81, &[0x16, 0x17, 0x18]),
    (0, 9, 0x80, &[0x21]), (0, 10, 0x80, &[0x22]), (1, 9, 0x80, &[0x23]), (1, 10, 0x80, &[0x24]),
    (0, 12, 0x80, &[0x20]), (1, 12, 0x80, &[0x25]), (0, 11, 0x80, &[0x17]), (1, 11, 0x80, &[0x18]),
    (0, 18, 0x80, &[0x1B]), (1, 18, 0x80, &[0x1F]),
    (0, 16, 0x80, &[0x19]), (1, 16, 0x80, &[0x1A]),   // load: the deck's "track loaded" lamp
    (0, 19, 0x80, &[0x0B]), (0, 20, 0x80, &[0x0C]), (0, 21, 0x80, &[0x0D]), (0, 22, 0x80, &[0x0E]),
    (1, 19, 0x80, &[0x13]), (1, 20, 0x80, &[0x14]), (1, 21, 0x80, &[0x15]), (1, 22, 0x80, &[0x16]),
    (0, 23, 0x80, &[0x0F]), (0, 24, 0x80, &[0x10]), (1, 23, 0x80, &[0x11]), (1, 24, 0x80, &[0x12]),
    (2, 1, 0x80, &[0x1D]),   // the USB lamp
];

/// Report 0x80's and 0x81's lengths, the ID included.
const TOP_LEN: usize = 38;
const BOTTOM_LEN: usize = 33;

fn rel7(d: i32) -> u8 { if d >= 0 { d.min(63) as u8 } else { (128 + d.max(-63)) as u8 } }
fn u16le(r: &[u8], at: usize) -> Option<u16> { Some(u16::from_le_bytes([*r.get(at)?, *r.get(at + 1)?])) }

/// Reports in, MIDI out.  The S2 sends nothing while idle, so its first
/// report is already a change: buttons start released (a press that wakes
/// it fires), every fader and knob reports where it is, and the jogs and
/// encoders, which only count, take it as their starting point.
#[derive(Default)]
pub struct Decoder {
    short: Option<Vec<u8>>,
    long: Option<Vec<u8>>,
    /// Each fader's top of travel as seen so far (see [`top_of`]).
    tops: Vec<u16>,
}

/// Where a fader's travel ends.  The channel faders stop short of 4095: on
/// the unit about 3200 (7-bit 99 at the top), so scaled to 4095 they never
/// reached the mixer's own fader at the top and soft takeover never caught
/// them.  A unit that goes further widens it as it is seen.
fn top_of(cc: u8) -> u16 { if cc == 7 { 3199 } else { 4095 } }

impl Decoder {
    pub fn new() -> Decoder { Decoder::default() }

    /// One HID report (its ID first) → MIDI messages.
    pub fn report(&mut self, r: &[u8]) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        match r.first() {
            Some(&SHORT) if r.len() >= 16 => {
                let prev = self.short.get_or_insert_with(|| {
                    let mut p = r.to_vec();
                    p[9..16].fill(0);   // released
                    p
                });
                {
                    for &(byte, mask, ch, note) in BUTTONS {
                        let (was, is) = (prev[byte] & mask != 0, r[byte] & mask != 0);
                        if was != is { out.push(if is { vec![0x90 | ch, note, 0x7F] } else { vec![0x80 | ch, note, 0] }); }
                    }
                    for &(at, ch) in JOGS {
                        let mut d = i32::from(r[at].wrapping_sub(prev[at]) as i8);
                        while d != 0 {
                            let step = d.clamp(-63, 63);
                            out.push(vec![0xB0 | ch, 1, rel7(step)]);
                            d -= step;
                        }
                    }
                }
                self.short = Some(r.to_vec());
            }
            Some(&LONG) if r.len() >= 0x33 => {
                let first = self.long.is_none();
                if self.tops.is_empty() { self.tops = FADERS.iter().map(|f| top_of(f.2)).collect(); }
                let prev = self.long.get_or_insert_with(|| r.to_vec());
                {
                    for &(byte, high, ch, cc) in ENCODERS {
                        let nib = |b: u8| if high { b >> 4 } else { b & 0x0F };
                        let d = ((i32::from(nib(r[byte])) - i32::from(nib(prev[byte])) + 8).rem_euclid(16)) - 8;
                        if d != 0 { out.push(vec![0xB0 | ch, cc, rel7(d)]); }
                    }
                    for (k, &(at, ch, cc)) in FADERS.iter().enumerate() {
                        let (Some(was), Some(is)) = (u16le(prev, at), u16le(r, at)) else { continue };
                        let is = is.min(4095);
                        if cc == 0xFF {
                            if was.min(4095) == is && !first { continue; }
                            let bend = u16::from(is) << 2;   // 0..16380, sent as 14 bits
                            out.push(vec![0xE0 | ch, (bend & 0x7F) as u8, (bend >> 7) as u8]);
                        } else {
                            let top = &mut self.tops[k];
                            *top = (*top).max(is);
                            let seven = |v: u16| ((u32::from(v.min(*top)) * 127 + u32::from(*top) / 2) / u32::from(*top)) as u8;
                            let (a, b) = (seven(was.min(4095)), seven(is));
                            if a != b || first { out.push(vec![0xB0 | ch, cc, b]); }
                        }
                    }
                }
                self.long = Some(r.to_vec());
            }
            _ => {}
        }
        out
    }
}

/// The lamps' two output reports, kept whole: a MIDI lamp message changes
/// a byte, and [`Lamps::reports`] hands back what must be written.
pub struct Lamps {
    top: Vec<u8>,
    bottom: Vec<u8>,
    dirty: [bool; 2],
}

impl Default for Lamps {
    fn default() -> Self {
        let mut top = vec![0u8; TOP_LEN];
        top[0] = 0x80;
        let mut bottom = vec![0u8; BOTTOM_LEN];
        bottom[0] = 0x81;
        Lamps { top, bottom, dirty: [true, true] }
    }
}

impl Lamps {
    pub fn new() -> Lamps { Lamps::default() }

    /// A Note On / Off (or CC) for a lamp.  Unknown lamps are ignored.
    pub fn midi(&mut self, m: &[u8]) {
        if m.len() < 3 { return; }
        let (st, ch, note) = (m[0] & 0xF0, m[0] & 0x0F, m[1]);
        let v = match st { 0x90 | 0xB0 => m[2].min(0x7F), 0x80 => 0, _ => return };
        let Some(&(_, _, rep, offs)) = LAMPS.iter().find(|l| l.0 == ch && l.1 == note) else { return };
        let (buf, i) = if rep == 0x80 { (&mut self.top, 0) } else { (&mut self.bottom, 1) };
        for &o in offs { if buf[o] != v { buf[o] = v; self.dirty[i] = true; } }
    }

    /// The output reports that changed since the last call (ID first).
    pub fn reports(&mut self) -> Vec<Vec<u8>> {
        let mut v = Vec::new();
        if self.dirty[0] { v.push(self.top.clone()); }
        if self.dirty[1] { v.push(self.bottom.clone()); }
        self.dirty = [false, false];
        v
    }
}

/// The S2 on Linux: its hidraw node (found by USB ID in sysfs), read and
/// written as plain files.  Your user needs read/write on the node: logged
/// in at the desktop, systemd's uaccess usually grants it; elsewhere, a
/// udev rule (see docs/hardware/control-surfaces.md).
#[cfg(target_os = "linux")]
pub mod hidraw {
    use std::fs::{File, OpenOptions};
    use std::io::{Read, Write};
    use std::path::PathBuf;

    /// `/dev/hidrawN` of the first device with this USB ID.
    pub fn find(vid: u16, pid: u16) -> Option<PathBuf> {
        let want = format!("HID_ID=0003:{vid:08X}:{pid:08X}");
        let mut nodes: Vec<_> = std::fs::read_dir("/sys/class/hidraw").ok()?.filter_map(Result::ok).collect();
        nodes.sort_by_key(|e| e.file_name());
        nodes.into_iter().find(|e| {
            std::fs::read_to_string(e.path().join("device/uevent")).is_ok_and(|u| u.lines().any(|l| l.eq_ignore_ascii_case(&want)))
        }).map(|e| PathBuf::from("/dev").join(e.file_name()))
    }

    /// An open S2: a reader (blocks for the next report) and a writer.
    pub fn open(path: &std::path::Path) -> std::io::Result<(Reader, Writer)> {
        let f = OpenOptions::new().read(true).write(true).open(path)?;
        let w = f.try_clone()?;
        Ok((Reader(f), Writer(w)))
    }

    pub struct Reader(File);
    impl Reader {
        /// The next report (ID first); an error when the device goes away.
        pub fn next(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            match self.0.read(buf)? { 0 => Err(std::io::ErrorKind::UnexpectedEof.into()), n => Ok(n) }
        }
    }

    pub struct Writer(File);
    impl Writer {
        pub fn send(&mut self, report: &[u8]) -> std::io::Result<()> { self.0.write_all(report) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn short() -> Vec<u8> { let mut r = vec![0u8; 22]; r[0] = SHORT; r }
    fn long() -> Vec<u8> { let mut r = vec![0u8; 64]; r[0] = LONG; r }

    /// The S2 is silent while idle, so its first report is a real change:
    /// the first press after plugging in fires (on the unit, PLAY A as the
    /// first thing touched was lost when the first report was only a
    /// baseline), and the faders say where they are.
    #[test]
    fn the_first_report_counts() {
        let mut d = Decoder::new();
        let mut r = short();
        r[1] = 200;                         // the jog somewhere: no movement from that
        r[0x0B] = 0x01;                     // PLAY A: the first thing touched
        assert_eq!(d.report(&r), vec![vec![0x90, 1, 0x7F]]);
        assert!(d.report(&r).is_empty(), "still held: nothing");
        r[0x0B] = 0;
        assert_eq!(d.report(&r), vec![vec![0x80, 1, 0]], "released");
        let mut l = long();
        l[0x05..0x07].copy_from_slice(&4095u16.to_le_bytes());
        let got = d.report(&l);
        assert!(got.contains(&vec![0xB2, 1, 127]), "the crossfader where it is: {got:?}");
        assert_eq!(got.iter().filter(|m| m[0] & 0xF0 == 0xB0 && m[1] == 4 && m[0] & 0x0F == 2).count(), 0, "browse doesn't move");
        assert!(d.report(&l).is_empty());
    }

    #[test]
    fn buttons_by_deck() {
        let mut d = Decoder::new();
        assert!(d.report(&short()).is_empty(), "nothing pressed");
        let mut r = short();
        r[0x0B] = 0x01 | 0x02;              // PLAY A, CUE A
        r[0x09] = 0x04;                     // SYNC B
        r[0x0A] = 0x01;                     // jog touch A
        let mut got = d.report(&r);
        got.sort();
        assert_eq!(got, vec![vec![0x90, 1, 0x7F], vec![0x90, 2, 0x7F], vec![0x90, 15, 0x7F], vec![0x91, 3, 0x7F]]);
    }

    #[test]
    fn the_jog_is_the_low_byte_only() {
        let mut d = Decoder::new();
        let mut r = short();
        r[1] = 250;
        r[3] = 0x10; r[4] = 0x20;           // the timestamp
        d.report(&r);
        r[1] = 4;                           // +10 across the wrap
        r[3] = 0x90; r[4] = 0x7F;           // the timestamp runs on: no movement from it
        assert_eq!(d.report(&r), vec![vec![0xB0, 1, 10]]);
        r[3] = 0x00; r[4] = 0x01;           // only the timestamp changed
        assert!(d.report(&r).is_empty(), "a still wheel stays still");
        r[5] = 0xFD;                        // deck B back 3
        assert_eq!(d.report(&r), vec![vec![0xB1, 1, 125]]);
    }

    #[test]
    fn faders_encoders_and_the_tempo_fader() {
        let mut d = Decoder::new();
        let mut r = long();
        r[0x07..0x09].copy_from_slice(&2048u16.to_le_bytes());
        r[0x05..0x07].copy_from_slice(&0u16.to_le_bytes());
        r[0x02] = 0x0F;                     // browse nibble 15
        d.report(&r);                       // (each fader where it is)
        r[0x07..0x09].copy_from_slice(&4095u16.to_le_bytes());
        r[0x05..0x07].copy_from_slice(&4095u16.to_le_bytes());   // crossfader to the right
        r[0x02] = 0x01;                     // 15 → 1 = +2 across the wrap
        let got = d.report(&r);
        assert!(got.contains(&vec![0xB2, 4, 2]), "{got:?}");
        assert!(got.contains(&vec![0xB2, 1, 127]), "{got:?}");
        let bend = 4095u16 << 2;
        assert!(got.contains(&vec![0xE0, (bend & 0x7F) as u8, (bend >> 7) as u8]), "{got:?}");
        r[0x05..0x07].copy_from_slice(&4090u16.to_le_bytes());   // under one 7-bit step
        assert!(d.report(&r).is_empty());
    }

    /// A channel fader at the top of its real travel (~3200) is 127, so it
    /// can meet a mixer fader parked at full; EQ HI is 0x27, LOW 0x2B.
    #[test]
    fn channel_faders_span_their_travel_and_the_eq_is_the_right_way_round() {
        let mut d = Decoder::new();
        let mut r = long();
        d.report(&r);
        r[0x13..0x15].copy_from_slice(&3190u16.to_le_bytes());   // volume A near its top
        r[0x27..0x29].copy_from_slice(&4095u16.to_le_bytes());   // EQ HI A full
        let got = d.report(&r);
        assert!(got.contains(&vec![0xB0, 7, 127]), "{got:?}");
        assert!(got.contains(&vec![0xB0, 8, 127]), "HI is CC 8: {got:?}");
        r[0x13..0x15].copy_from_slice(&1600u16.to_le_bytes());   // half way
        assert_eq!(d.report(&r), vec![vec![0xB0, 7, 64]]);
        r[0x13..0x15].copy_from_slice(&4000u16.to_le_bytes());   // a unit that goes further: the range widens
        assert_eq!(d.report(&r), vec![vec![0xB0, 7, 127]]);
        r[0x13..0x15].copy_from_slice(&2000u16.to_le_bytes());
        assert_eq!(d.report(&r), vec![vec![0xB0, 7, 64]]);
    }

    #[test]
    fn lamps_fill_the_output_reports() {
        let mut l = Lamps::new();
        assert_eq!(l.reports().len(), 2, "both written once at the start (all off)");
        l.midi(&[0x90, 1, 0x7F]);           // PLAY A
        let r = l.reports();
        assert_eq!(r.len(), 1);
        assert_eq!((r[0][0], r[0][0x1C], r[0].len()), (0x81, 0x7F, 33));
        l.midi(&[0x90, 1, 0x7F]);
        assert!(l.reports().is_empty(), "no change, nothing to write");
        l.midi(&[0x91, 9, 0x40]);           // LOOP IN B, half
        let r = l.reports();
        assert_eq!((r[0][0], r[0][0x23], r[0].len()), (0x80, 0x40, 38));
        l.midi(&[0x90, 5, 0x7F]);           // pad 1 A: white
        assert_eq!(&l.reports()[0][1..4], &[0x7F, 0x7F, 0x7F]);
        l.midi(&[0x80, 1, 0]);
        assert_eq!(l.reports()[0][0x1C], 0);
    }

    #[test]
    fn every_button_has_its_own_note() {
        let mut seen = std::collections::HashSet::new();
        for &(byte, mask, ch, note) in BUTTONS {
            assert!(seen.insert((ch, note)), "note {note} on {ch} twice");
            assert!(mask.count_ones() == 1 && (9..16).contains(&byte));
        }
        let mut bits = std::collections::HashSet::new();
        for &(byte, mask, ..) in BUTTONS { assert!(bits.insert((byte, mask)), "bit {byte}:{mask:02X} twice"); }
    }
}
