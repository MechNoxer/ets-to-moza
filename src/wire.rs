//! Receiving indicator state from the in-game plugin.
//!
//! Mirrors `plugin/include/etm_wire.h` field for field. Any change there must
//! be made here too.

use std::net::{SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use crate::error::Result;

const MAGIC: u32 = 0x314D_5445;
const VERSION: u8 = 1;
const SIZE: usize = 12;

pub const DEFAULT_PORT: u16 = 27650;

const FLAG_LEFT_ON: u8 = 1 << 0;
const FLAG_RIGHT_ON: u8 = 1 << 1;
const FLAG_LEFT_LAMP: u8 = 1 << 2;
const FLAG_RIGHT_LAMP: u8 = 1 << 3;
const FLAG_ELECTRIC: u8 = 1 << 4;
const FLAG_PAUSED: u8 = 1 << 5;

/// How long without a packet before the game counts as gone.
///
/// The plugin heartbeats every 250ms, so this allows three to go missing
/// before we act. Long enough to ride out a stutter, short enough that the LED
/// does not sit stuck on an indicator after the game quits.
const STALE_AFTER: Duration = Duration::from_millis(900);

/// One decoded indicator state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Indicators {
    /// The stalk is engaged, regardless of the lamp's flash phase.
    pub left_on: bool,
    pub right_on: bool,

    /// The lamp is lit at this instant. This is what the LED follows, so that
    /// it flashes in step with the game rather than on a timer of our own.
    pub left_lamp: bool,
    pub right_lamp: bool,

    pub electric: bool,
    pub paused: bool,
}

impl Indicators {
    fn decode(bytes: &[u8]) -> Option<(u32, Indicators)> {
        if bytes.len() < SIZE {
            return None;
        }

        let magic = u32::from_le_bytes(bytes[0..4].try_into().ok()?);
        let sequence = u32::from_le_bytes(bytes[4..8].try_into().ok()?);
        let version = bytes[8];
        let flags = bytes[9];

        if magic != MAGIC || version != VERSION {
            return None;
        }

        Some((
            sequence,
            Indicators {
                left_on: flags & FLAG_LEFT_ON != 0,
                right_on: flags & FLAG_RIGHT_ON != 0,
                left_lamp: flags & FLAG_LEFT_LAMP != 0,
                right_lamp: flags & FLAG_RIGHT_LAMP != 0,
                electric: flags & FLAG_ELECTRIC != 0,
                paused: flags & FLAG_PAUSED != 0,
            },
        ))
    }
}

/// What the app currently believes about the game.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameState {
    /// No packet recently. The game is not running, or the plugin is missing.
    Absent,
    /// Receiving packets.
    Live(Indicators),
}

/// Listens for the plugin's datagrams.
pub struct Listener {
    socket: UdpSocket,
    last_packet: Option<Instant>,
    last_sequence: u32,
    state: Indicators,
}

impl Listener {
    pub fn bind(addr: SocketAddr) -> Result<Self> {
        let socket = UdpSocket::bind(addr)?;
        // A short timeout rather than non-blocking: it lets the run loop park
        // on the socket instead of spinning, while still waking often enough
        // to notice a Ctrl-C and to time the game out.
        socket.set_read_timeout(Some(Duration::from_millis(100)))?;
        Ok(Listener {
            socket,
            last_packet: None,
            last_sequence: 0,
            state: Indicators::default(),
        })
    }

    pub fn local_addr(&self) -> Result<SocketAddr> {
        Ok(self.socket.local_addr()?)
    }

    /// Drain anything waiting and report the resulting state.
    ///
    /// Blocks for up to the socket's timeout when nothing has arrived, so a
    /// caller can treat this as the loop's pacing.
    pub fn poll(&mut self) -> GameState {
        let mut buffer = [0u8; 64];

        loop {
            match self.socket.recv_from(&mut buffer) {
                Ok((n, _from)) => {
                    if let Some((sequence, state)) = Indicators::decode(&buffer[..n]) {
                        // UDP may reorder even on loopback. An older packet
                        // would otherwise undo a newer one for a whole frame,
                        // which on a flashing LED is visible.
                        //
                        // The comparison wraps deliberately: the plugin's
                        // counter is u32 and a long session could roll it over.
                        if sequence.wrapping_sub(self.last_sequence) as i32 > 0
                            || self.last_packet.is_none()
                        {
                            self.last_sequence = sequence;
                            self.state = state;
                        }
                        self.last_packet = Some(Instant::now());
                    }
                    // Keep draining: several packets may have queued up, and
                    // only the newest describes the present.
                }
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut =>
                {
                    break;
                }
                Err(_) => break,
            }
        }

        match self.last_packet {
            Some(at) if at.elapsed() < STALE_AFTER => GameState::Live(self.state),
            _ => GameState::Absent,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(sequence: u32, flags: u8) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&MAGIC.to_le_bytes());
        bytes.extend_from_slice(&sequence.to_le_bytes());
        bytes.push(VERSION);
        bytes.push(flags);
        bytes.extend_from_slice(&[0, 0]);
        bytes
    }

    #[test]
    fn layout_matches_the_header() {
        assert_eq!(packet(1, 0).len(), SIZE);
    }

    #[test]
    fn decodes_flags() {
        let (sequence, state) =
            Indicators::decode(&packet(7, FLAG_LEFT_ON | FLAG_LEFT_LAMP | FLAG_ELECTRIC)).unwrap();
        assert_eq!(sequence, 7);
        assert!(state.left_on);
        assert!(state.left_lamp);
        assert!(state.electric);
        assert!(!state.right_on);
        assert!(!state.paused);
    }

    #[test]
    fn rejects_foreign_datagrams() {
        assert!(Indicators::decode(b"hello").is_none());

        let mut wrong_magic = packet(1, 0);
        wrong_magic[0] ^= 0xff;
        assert!(Indicators::decode(&wrong_magic).is_none());

        let mut wrong_version = packet(1, 0);
        wrong_version[8] = VERSION + 1;
        assert!(Indicators::decode(&wrong_version).is_none());
    }

    #[test]
    fn hazards_light_both_sides() {
        let (_, state) = Indicators::decode(&packet(
            1,
            FLAG_LEFT_ON | FLAG_RIGHT_ON | FLAG_LEFT_LAMP | FLAG_RIGHT_LAMP,
        ))
        .unwrap();
        assert!(state.left_lamp && state.right_lamp);
    }
}
