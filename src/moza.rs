//! The MOZA serial protocol, as far as this app needs it.
//!
//! The base exposes a USB CDC interface — `/dev/ttyACM*` on Linux, a `COM`
//! port on Windows — and every setting, including the wheel's, is reached by
//! writing framed messages to it. The wheel is not a USB device of its own: it
//! hangs off the base over the quick release, so messages for it are addressed
//! to the wheel's device id and sent to the base all the same.
//!
//! The framing is not published by MOZA. It was recovered from the protocol
//! tables in Boxflat (<https://github.com/Lawstorant/boxflat>, GPL-3.0), which
//! is the reference implementation for talking to this hardware on Linux, and
//! then checked against a real base: every read this module issues was
//! answered with a well-formed, correctly-checksummed reply.
//!
//! A frame is:
//!
//! ```text
//! 7e | len | group | device | id... | payload... | checksum
//!      \_____ len = id.len() + payload.len() ______/
//! ```
//!
//! and the checksum is `(13 + sum of every preceding byte) % 256`.

use std::io::{Read, Write};
use std::time::{Duration, Instant};

use serialport::SerialPort;

use crate::error::{Error, Result};

/// Gudsen's USB vendor id, used to find the base without hardcoding a port.
pub const USB_VENDOR_ID: u16 = 0x346e;

/// Every frame starts with this byte.
const MESSAGE_START: u8 = 0x7e;

/// Seed for the checksum. Not a length or a version — just a constant.
const CHECKSUM_MAGIC: u8 = 13;

/// The wheel's device id. Wheels have reported on others historically, but
/// everything current answers here, and this base confirmed it.
const DEVICE_WHEEL: u8 = 23;

/// Request groups. A reply repeats the request's group with bit 7 set.
const GROUP_READ: u8 = 64;
const GROUP_WRITE: u8 = 63;

/// Per-button colour, `[31, 1, 255, n]` for zero-based button `n`.
const ID_BUTTON_COLOR: [u8; 3] = [31, 1, 255];

/// Button LED brightness, 0-100.
const ID_BUTTONS_BRIGHTNESS: [u8; 3] = [27, 1, 255];

/// How many button LEDs the protocol addresses.
///
/// Indices 11-14 exist only on the TSW; other wheels answer for 1-10. A wheel
/// that does not have a given LED simply does not light it, so probing is
/// harmless either way.
pub const BUTTON_COUNT: u8 = 14;

/// An RGB colour as the wheel takes it: one byte per channel, no gamma.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    fn as_bytes(self) -> [u8; 3] {
        [self.0, self.1, self.2]
    }
}

impl std::fmt::Display for Rgb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "#{:02x}{:02x}{:02x}", self.0, self.1, self.2)
    }
}

/// Swap a byte's nibbles.
///
/// Replies carry the device id with its nibbles exchanged — 23 (`0x17`) comes
/// back as `0x71`. There is no documented reason for it; it is simply what the
/// hardware does, and a reply is unrecognisable without undoing it.
fn swap_nibbles(value: u8) -> u8 {
    (value << 4) | (value >> 4)
}

fn checksum(bytes: &[u8]) -> u8 {
    bytes
        .iter()
        .fold(CHECKSUM_MAGIC, |acc, b| acc.wrapping_add(*b))
}

/// Build one frame. `id` identifies the setting, `payload` is its value.
fn encode(group: u8, device: u8, id: &[u8], payload: &[u8]) -> Vec<u8> {
    let mut frame = Vec::with_capacity(id.len() + payload.len() + 5);
    frame.push(MESSAGE_START);
    frame.push((id.len() + payload.len()) as u8);
    frame.push(group);
    frame.push(device);
    frame.extend_from_slice(id);
    frame.extend_from_slice(payload);
    frame.push(checksum(&frame));
    frame
}

/// A decoded reply.
#[derive(Debug, Clone)]
pub struct Reply {
    /// Request group this answers, with bit 7 already cleared.
    pub group: u8,
    /// Device that answered, with its nibbles already un-swapped.
    pub device: u8,
    /// The id bytes followed by the value, exactly as received.
    pub body: Vec<u8>,
}

impl Reply {
    /// The value following `id`, if this reply is for `id`.
    fn value_for(&self, id: &[u8]) -> Option<&[u8]> {
        self.body.strip_prefix(id)
    }
}

/// Pull every complete, checksum-valid frame out of `buf`.
///
/// Returns the replies and how many bytes were consumed, so a caller can keep
/// the remainder and append to it. Bytes that cannot begin a valid frame are
/// skipped: the wheel volunteers unsolicited diagnostic chatter (heartbeat
/// counters, radio statistics) on the same wire, and a reader that insisted
/// every byte belonged to it would never get anywhere.
fn decode(buf: &[u8]) -> (Vec<Reply>, usize) {
    let mut replies = Vec::new();
    let mut at = 0;

    while at < buf.len() {
        if buf[at] != MESSAGE_START {
            at += 1;
            continue;
        }

        // Need the length byte before the frame's extent is even known.
        let Some(&len) = buf.get(at + 1) else { break };
        let total = len as usize + 5;
        if at + total > buf.len() {
            // A partial frame. Stop and leave it for the next read.
            break;
        }

        let frame = &buf[at..at + total];
        let (&given, body) = frame.split_last().expect("frame is never empty");
        if checksum(body) != given {
            // Either a corrupt frame or a 0x7e that was really payload. Either
            // way, resume the search one byte on rather than trusting a length
            // that may not be one.
            at += 1;
            continue;
        }

        replies.push(Reply {
            group: frame[2] & 0x7f,
            device: swap_nibbles(frame[3]),
            body: frame[4..total - 1].to_vec(),
        });
        at += total;
    }

    (replies, at)
}

/// An open connection to a MOZA base.
pub struct Wheel {
    port: Box<dyn SerialPort>,
    /// Bytes received but not yet forming a complete frame.
    pending: Vec<u8>,
    path: String,
}

impl Wheel {
    /// Find the base's serial port by USB vendor id.
    ///
    /// Matching on the vendor rather than a fixed path keeps this working
    /// across both platforms and across whatever `ttyACM`/`COM` number the
    /// device happens to land on.
    pub fn discover() -> Result<String> {
        let ports = serialport::available_ports()?;
        let mut candidates = ports.into_iter().filter_map(|p| match &p.port_type {
            serialport::SerialPortType::UsbPort(info) if info.vid == USB_VENDOR_ID => {
                Some((p.port_name.clone(), info.product.clone()))
            }
            _ => None,
        });

        match candidates.next() {
            Some((name, product)) => {
                if let Some(product) = product {
                    eprintln!("using {name} ({product})");
                }
                Ok(name)
            }
            None => Err(Error::NoDevice),
        }
    }

    /// Open `path`, or whatever `discover` turns up when it is `None`.
    pub fn open(path: Option<&str>) -> Result<Self> {
        let path = match path {
            Some(p) if !p.is_empty() => p.to_string(),
            _ => Self::discover()?,
        };

        // Not exclusive: Boxflat holds the port non-exclusively too, and
        // refusing to share would make this app and the vendor's own
        // configuration tool unable to run at the same time.
        let port = serialport::new(&path, 115_200)
            .timeout(Duration::from_millis(50))
            .open()
            .map_err(|e| Error::Open {
                path: path.clone(),
                source: e,
            })?;

        Ok(Wheel {
            port,
            pending: Vec::new(),
            path,
        })
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    fn send(&mut self, group: u8, id: &[u8], payload: &[u8]) -> Result<()> {
        let frame = encode(group, DEVICE_WHEEL, id, payload);
        self.port.write_all(&frame)?;
        self.port.flush()?;
        Ok(())
    }

    /// Set one button's LED colour. `index` is 1-based, as the settings are.
    pub fn set_button_color(&mut self, index: u8, color: Rgb) -> Result<()> {
        let id = button_color_id(index)?;
        self.send(GROUP_WRITE, &id, &color.as_bytes())
    }

    /// Read one button's LED colour. `None` if the wheel did not answer.
    pub fn read_button_color(&mut self, index: u8) -> Result<Option<Rgb>> {
        let id = button_color_id(index)?;
        self.send(GROUP_READ, &id, &[0, 0, 0])?;
        Ok(self
            .await_reply(&id)?
            .and_then(|v| match v[..] {
                [r, g, b, ..] => Some(Rgb(r, g, b)),
                _ => None,
            }))
    }

    /// Read the shared button brightness. `None` if the wheel did not answer.
    pub fn read_buttons_brightness(&mut self) -> Result<Option<u8>> {
        self.send(GROUP_READ, &ID_BUTTONS_BRIGHTNESS, &[0])?;
        Ok(self
            .await_reply(&ID_BUTTONS_BRIGHTNESS)?
            .and_then(|v| v.first().copied()))
    }

    /// Wait briefly for a reply addressed to `id`.
    ///
    /// Anything else arriving in the meantime is discarded rather than queued:
    /// the diagnostic chatter is continuous, so holding on to it would only
    /// grow a buffer nobody reads.
    fn await_reply(&mut self, id: &[u8]) -> Result<Option<Vec<u8>>> {
        let deadline = Instant::now() + Duration::from_millis(400);
        let mut chunk = [0u8; 256];

        while Instant::now() < deadline {
            match self.port.read(&mut chunk) {
                Ok(0) => {}
                Ok(n) => self.pending.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::TimedOut => {}
                Err(e) => return Err(e.into()),
            }

            let (replies, consumed) = decode(&self.pending);
            self.pending.drain(..consumed);

            for reply in replies {
                if reply.group == GROUP_READ && reply.device == DEVICE_WHEEL {
                    if let Some(value) = reply.value_for(id) {
                        return Ok(Some(value.to_vec()));
                    }
                }
            }
        }

        Ok(None)
    }
}

fn button_color_id(index: u8) -> Result<[u8; 4]> {
    if index < 1 || index > BUTTON_COUNT {
        return Err(Error::Range {
            what: "button index",
            value: index as u32,
            max: BUTTON_COUNT as u32,
        });
    }
    let mut id = [0u8; 4];
    id[..3].copy_from_slice(&ID_BUTTON_COLOR);
    id[3] = index - 1;
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The exact bytes this app put on the wire during hardware verification,
    /// and the exact reply the base sent back. If the framing ever changes,
    /// this is the test that should fail.
    #[test]
    fn encodes_the_frame_the_hardware_accepted() {
        // Read button-color1: 7e 07 40 17 1f 01 ff 00 00 00 00 08
        let frame = encode(GROUP_READ, DEVICE_WHEEL, &[31, 1, 255, 0], &[0, 0, 0]);
        assert_eq!(
            frame,
            vec![0x7e, 0x07, 0x40, 0x17, 0x1f, 0x01, 0xff, 0x00, 0x00, 0x00, 0x00, 0x08]
        );

        // Read buttons-brightness: 7e 04 40 17 1b 01 ff 00 01
        let frame = encode(GROUP_READ, DEVICE_WHEEL, &ID_BUTTONS_BRIGHTNESS, &[0]);
        assert_eq!(
            frame,
            vec![0x7e, 0x04, 0x40, 0x17, 0x1b, 0x01, 0xff, 0x00, 0x01]
        );
    }

    #[test]
    fn decodes_a_real_reply() {
        // button-color1 = white, as the base actually answered.
        let bytes = [
            0x7e, 0x07, 0xc0, 0x71, 0x1f, 0x01, 0xff, 0x00, 0xff, 0xff, 0xff, 0xdf,
        ];
        let (replies, consumed) = decode(&bytes);
        assert_eq!(consumed, bytes.len());
        assert_eq!(replies.len(), 1);

        let reply = &replies[0];
        assert_eq!(reply.group, GROUP_READ);
        assert_eq!(reply.device, DEVICE_WHEEL);
        assert_eq!(
            reply.value_for(&[31, 1, 255, 0]),
            Some(&[0xff, 0xff, 0xff][..])
        );
    }

    /// The wheel interleaves text diagnostics with real replies. A reader has
    /// to walk past them without losing the reply that follows.
    #[test]
    fn skips_diagnostic_chatter() {
        let mut bytes = vec![
            // "ShiftMode:1" as the wheel sends it
            0x7e, 0x0d, 0x0e, 0x71, 0x05, 0x53, 0x68, 0x69, 0x66, 0x74, 0x4d, 0x6f, 0x64, 0x65,
            0x3a, 0x31, 0x0a, 0x14,
        ];
        bytes.extend_from_slice(&[
            0x7e, 0x04, 0xc0, 0x71, 0x1b, 0x01, 0xff, 0x50, 0x2b, // brightness = 80
        ]);

        let (replies, consumed) = decode(&bytes);
        assert_eq!(consumed, bytes.len());
        assert_eq!(replies.len(), 2);
        assert_eq!(
            replies[1].value_for(&ID_BUTTONS_BRIGHTNESS),
            Some(&[80][..])
        );
    }

    #[test]
    fn keeps_a_partial_frame_for_later() {
        let whole = [
            0x7e, 0x04, 0xc0, 0x71, 0x1b, 0x01, 0xff, 0x50, 0x2b,
        ];
        let (replies, consumed) = decode(&whole[..5]);
        assert!(replies.is_empty());
        assert_eq!(consumed, 0, "an incomplete frame must not be consumed");

        let (replies, consumed) = decode(&whole);
        assert_eq!(replies.len(), 1);
        assert_eq!(consumed, whole.len());
    }

    #[test]
    fn rejects_an_index_the_protocol_has_no_slot_for() {
        assert!(button_color_id(0).is_err());
        assert!(button_color_id(BUTTON_COUNT + 1).is_err());
        assert_eq!(button_color_id(1).unwrap(), [31, 1, 255, 0]);
        assert_eq!(button_color_id(14).unwrap(), [31, 1, 255, 13]);
    }
}
